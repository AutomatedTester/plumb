//! The hub service probes connect to (`spec/probe.md`, "Service probes"):
//! a WebSocket endpoint that admits each probe by its token, answers
//! `hello` with `welcome`, keeps every process's pending work, passes on
//! what the probes record, and moves every process's clock together.
//!
//! A session opens with the services it runs. A token admits one
//! connection per process (`hello`'s `pid`). A service is idle when every
//! one of its connected processes is idle, leaving out periodic work; its
//! clock has moved when every process's has.

use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use plumb_protocol::protocol::{
    LogLevel, ProbeClockState, ServiceProbeCommand, ServiceProbeMessage, ServiceWork,
};
use plumb_protocol::services::PeriodicWork;
use plumb_protocol::timeline::{ClockMode, Origin, ServiceBody};
use plumb_protocol::tool::{ToolError, ToolResult};
use serde_json::Value;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::Message;

use crate::token::TokenKey;

/// How long a probe has to say `hello` once connected.
pub const HELLO_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a probe has to answer a command.
pub const REPLY_TIMEOUT: Duration = Duration::from_secs(30);

/// What a session tells its probes in `welcome`.
#[derive(Debug, Clone)]
pub struct SessionClock {
    pub clock: ClockMode,
    /// The clock's position, a `Date.now` value.
    pub now_ms: f64,
    pub seed: u32,
}

/// What the hub passes on from the probes.
#[derive(Debug, Clone, PartialEq)]
pub enum HubEvent {
    /// A process's probe was welcomed.
    Connected {
        session: String,
        service: String,
        pid: u64,
    },
    /// A process's probe went away.
    Disconnected {
        session: String,
        service: String,
        pid: u64,
    },
    /// Something the service did, for the service stream. Its origin's
    /// process is `service:<service>`; records claiming any other are
    /// dropped.
    Record {
        session: String,
        service: String,
        origin: Origin,
        body: ServiceBody,
    },
    /// A time source the probe could not take over.
    Escaped {
        session: String,
        service: String,
        api: String,
        detail: Option<String>,
    },
    Log {
        session: String,
        service: String,
        level: LogLevel,
        text: String,
    },
}

/// One connected process.
struct Process {
    work: Vec<ServiceWork>,
    next_due_ms: Option<f64>,
    commands: mpsc::UnboundedSender<Message>,
    replies: BTreeMap<u64, oneshot::Sender<Result<Value, String>>>,
}

struct Session {
    clock: SessionClock,
    /// Each service the session runs, with its periodic work.
    services: BTreeMap<String, Vec<PeriodicWork>>,
    /// The processes a token has admitted, by service and pid.
    admitted: BTreeSet<(String, u64)>,
    processes: BTreeMap<(String, u64), Process>,
}

struct State {
    sessions: BTreeMap<String, Session>,
    next_id: u64,
}

/// The hub. Cloning it shares it.
#[derive(Clone)]
pub struct Hub {
    key: TokenKey,
    state: Arc<Mutex<State>>,
    events: mpsc::UnboundedSender<HubEvent>,
    changed: Arc<watch::Sender<u64>>,
}

/// Why a probe was refused: the close reason it is sent.
fn refuse(reason: impl Into<String>) -> Message {
    Message::Close(Some(CloseFrame {
        code: CloseCode::Policy,
        reason: reason.into().into(),
    }))
}

impl Hub {
    /// A hub whose tokens `key` signs. Its events arrive on the receiver.
    pub fn new(key: TokenKey) -> (Hub, mpsc::UnboundedReceiver<HubEvent>) {
        let (events, rx) = mpsc::unbounded_channel();
        let (changed, _) = watch::channel(0);
        let hub = Hub {
            key,
            state: Arc::new(Mutex::new(State {
                sessions: BTreeMap::new(),
                next_id: 0,
            })),
            events,
            changed: Arc::new(changed),
        };
        (hub, rx)
    }

    /// The key the hub admits probes with, for [`crate::Environment::with_probe`].
    pub fn key(&self) -> &TokenKey {
        &self.key
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().expect("hub state")
    }

    /// Opens `session`, running `services` (each with its periodic work).
    pub fn open(
        &self,
        session: &str,
        clock: SessionClock,
        services: BTreeMap<String, Vec<PeriodicWork>>,
    ) {
        self.lock().sessions.insert(
            session.to_string(),
            Session {
                clock,
                services,
                admitted: BTreeSet::new(),
                processes: BTreeMap::new(),
            },
        );
        self.notify();
    }

    /// Closes `session`: its probes are disconnected.
    pub fn close(&self, session: &str) {
        let gone = self.lock().sessions.remove(session);
        if let Some(gone) = gone {
            for process in gone.processes.values() {
                let _ = process.commands.send(refuse("the session ended"));
            }
        }
        self.notify();
    }

    /// Ticks whenever any process's work changes or a process comes or goes.
    pub fn changes(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    fn notify(&self) {
        self.changed.send_modify(|n| *n += 1);
    }

    /// The services with a probe connected in `session`.
    pub fn connected(&self, session: &str) -> BTreeSet<String> {
        let state = self.lock();
        state
            .sessions
            .get(session)
            .map(|s| {
                s.processes
                    .keys()
                    .map(|(service, _)| service.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The pending work, leaving out periodic work, of every process in
    /// `session`, by service. Empty when the session's services are idle.
    pub fn busy(&self, session: &str) -> Vec<(String, ServiceWork)> {
        let state = self.lock();
        let Some(s) = state.sessions.get(session) else {
            return Vec::new();
        };
        s.processes
            .iter()
            .flat_map(|((service, _), p)| {
                p.work
                    .iter()
                    .filter(|w| w.periodic != Some(true))
                    .map(move |w| (service.clone(), w.clone()))
            })
            .collect()
    }

    /// When the earliest timer of any process in `session` falls due.
    pub fn next_due(&self, session: &str) -> Option<f64> {
        let state = self.lock();
        let s = state.sessions.get(session)?;
        s.processes
            .values()
            .filter_map(|p| p.next_due_ms)
            .reduce(f64::min)
    }

    /// Moves the clock of every process in `session` to `to_ms`, together,
    /// and waits for each to answer. A refusal or a probe that does not
    /// answer is a tool error.
    pub async fn advance(
        &self,
        session: &str,
        to_ms: f64,
    ) -> ToolResult<Vec<(String, ProbeClockState)>> {
        let waiting = {
            let mut state = self.lock();
            let id = state.next_id;
            state.next_id += 1;
            let s = state.sessions.get_mut(session).ok_or_else(|| {
                ToolError::Internal(format!("no session {session} in the service hub"))
            })?;
            s.clock.now_ms = to_ms;
            let command = serde_json::to_string(&ServiceProbeCommand::ClockAdvance { id, to_ms })
                .expect("a command");
            let mut waiting = Vec::new();
            for ((service, pid), process) in s.processes.iter_mut() {
                let (tx, rx) = oneshot::channel();
                process.replies.insert(id, tx);
                let _ = process.commands.send(Message::Text(command.clone().into()));
                waiting.push((service.clone(), *pid, rx));
            }
            waiting
        };
        let mut states = Vec::new();
        for (service, pid, rx) in waiting {
            let answer = timeout(REPLY_TIMEOUT, rx).await;
            let result = match answer {
                Ok(Ok(Ok(value))) => value,
                Ok(Ok(Err(e))) => {
                    return Err(ToolError::Internal(format!(
                        "service {service} (pid {pid}) could not move its clock: {e}"
                    )))
                }
                Ok(Err(_)) => continue, // It went away: nothing left to move.
                Err(_) => {
                    return Err(ToolError::Internal(format!(
                        "service {service} (pid {pid}) did not move its clock within {} s",
                        REPLY_TIMEOUT.as_secs()
                    )))
                }
            };
            let clock: ProbeClockState = serde_json::from_value(result).map_err(|e| {
                ToolError::Internal(format!(
                    "service {service} (pid {pid}) answered clock.advance with {e}"
                ))
            })?;
            states.push((service, clock));
        }
        Ok(states)
    }

    /// Accepts probes on `addr` until the hub is dropped; returns the URL
    /// they connect to (`PLUMB_PROBE_URL`).
    pub async fn listen(&self, addr: SocketAddr) -> std::io::Result<String> {
        let listener = TcpListener::bind(addr).await?;
        let url = format!("ws://{}/probe", listener.local_addr()?);
        let hub = self.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let hub = hub.clone();
                tokio::spawn(async move { hub.serve(stream).await });
            }
        });
        Ok(url)
    }

    /// Serves one probe's connection until it closes.
    pub async fn serve(&self, stream: TcpStream) {
        let Ok(socket) = tokio_tungstenite::accept_async(stream).await else {
            return;
        };
        let (mut sink, mut source) = socket.split();
        let hello = match timeout(HELLO_TIMEOUT, next_text(&mut source)).await {
            Ok(Some(text)) => text,
            _ => {
                let _ = sink.send(refuse("no hello")).await;
                return;
            }
        };
        let (session, service, pid, welcome) = match self.admit(&hello) {
            Ok(admitted) => admitted,
            Err(reason) => {
                let _ = sink.send(refuse(reason)).await;
                let _ = sink.close().await;
                return;
            }
        };
        let (tx, mut rx) = mpsc::unbounded_channel::<Message>();
        {
            let mut state = self.lock();
            let Some(s) = state.sessions.get_mut(&session) else {
                return;
            };
            s.processes.insert(
                (service.clone(), pid),
                Process {
                    work: Vec::new(),
                    next_due_ms: None,
                    commands: tx.clone(),
                    replies: BTreeMap::new(),
                },
            );
        }
        let _ = tx.send(Message::Text(welcome.into()));
        let _ = self.events.send(HubEvent::Connected {
            session: session.clone(),
            service: service.clone(),
            pid,
        });
        self.notify();
        let writer = tokio::spawn(async move {
            while let Some(message) = rx.recv().await {
                let close = matches!(message, Message::Close(_));
                if sink.send(message).await.is_err() || close {
                    break;
                }
            }
            let _ = sink.close().await;
        });
        while let Some(text) = next_text(&mut source).await {
            if !self.receive(&session, &service, pid, &text) {
                break;
            }
        }
        writer.abort();
        let removed = {
            let mut state = self.lock();
            state
                .sessions
                .get_mut(&session)
                .and_then(|s| s.processes.remove(&(service.clone(), pid)))
        };
        if let Some(process) = removed {
            for (_, reply) in process.replies {
                drop(reply);
            }
        }
        let _ = self.events.send(HubEvent::Disconnected {
            session,
            service,
            pid,
        });
        self.notify();
    }

    /// Checks `hello`; returns the session, service, pid and the `welcome`
    /// to send, or why the probe is refused.
    fn admit(&self, hello: &str) -> Result<(String, String, u64, String), String> {
        let Ok(ServiceProbeMessage::Hello {
            protocol,
            service,
            pid,
            token,
            ..
        }) = serde_json::from_str(hello)
        else {
            return Err("the first message must be hello".into());
        };
        if protocol != 1 {
            return Err(format!(
                "protocol {protocol} is not one this daemon speaks (1)"
            ));
        }
        let mut state = self.lock();
        let found = state
            .sessions
            .iter()
            .find(|(id, s)| {
                s.services.contains_key(&service) && self.key.verify(&token, id, &service)
            })
            .map(|(id, _)| id.clone());
        let Some(session) = found else {
            return Err(format!("the token is not one for service {service}"));
        };
        let s = state.sessions.get_mut(&session).expect("found above");
        if !s.admitted.insert((service.clone(), pid)) {
            return Err(format!("the token was already used by process {pid}"));
        }
        let welcome = ServiceProbeCommand::Welcome {
            session: session.clone(),
            clock: s.clock.clock,
            now_ms: s.clock.now_ms,
            seed: s.clock.seed,
            periodic: s.services[&service].clone(),
        };
        Ok((
            session,
            service,
            pid,
            serde_json::to_string(&welcome).expect("welcome"),
        ))
    }

    /// Takes one message from a probe; false when the connection should end.
    fn receive(&self, session: &str, service: &str, pid: u64, text: &str) -> bool {
        let Ok(message) = serde_json::from_str::<ServiceProbeMessage>(text) else {
            let _ = self.events.send(HubEvent::Log {
                session: session.into(),
                service: service.into(),
                level: LogLevel::Warn,
                text: format!(
                    "the probe sent a message the contract does not have: {}",
                    truncate(text)
                ),
            });
            return true;
        };
        let event = |e: HubEvent| {
            let _ = self.events.send(e);
        };
        match message {
            ServiceProbeMessage::Hello { .. } => return false,
            ServiceProbeMessage::Work { items, next_due_ms } => {
                let mut state = self.lock();
                if let Some(p) = state
                    .sessions
                    .get_mut(session)
                    .and_then(|s| s.processes.get_mut(&(service.to_string(), pid)))
                {
                    p.work = items;
                    p.next_due_ms = next_due_ms;
                }
                drop(state);
                self.notify();
            }
            ServiceProbeMessage::Record { origin, body } => {
                if origin.process == format!("service:{service}") {
                    event(HubEvent::Record {
                        session: session.into(),
                        service: service.into(),
                        origin,
                        body,
                    });
                }
            }
            ServiceProbeMessage::Escaped { api, detail } => event(HubEvent::Escaped {
                session: session.into(),
                service: service.into(),
                api,
                detail,
            }),
            ServiceProbeMessage::Log { level, text } => event(HubEvent::Log {
                session: session.into(),
                service: service.into(),
                level,
                text,
            }),
            ServiceProbeMessage::Reply { id, result, error } => {
                let reply = {
                    let mut state = self.lock();
                    state
                        .sessions
                        .get_mut(session)
                        .and_then(|s| s.processes.get_mut(&(service.to_string(), pid)))
                        .and_then(|p| p.replies.remove(&id))
                };
                if let Some(reply) = reply {
                    let _ = reply.send(match (result, error) {
                        (_, Some(e)) => Err(e),
                        (Some(v), None) => Ok(v),
                        (None, None) => Err("a reply with neither result nor error".into()),
                    });
                }
            }
        }
        true
    }
}

async fn next_text<S>(source: &mut S) -> Option<String>
where
    S: futures_util::Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
{
    while let Some(message) = source.next().await {
        match message {
            Ok(Message::Text(text)) => return Some(text.to_string()),
            Ok(Message::Close(_)) | Err(_) => return None,
            Ok(_) => continue,
        }
    }
    None
}

fn truncate(text: &str) -> String {
    text.chars().take(200).collect()
}
