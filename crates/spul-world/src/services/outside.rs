//! What services ask of hosts that are no service here (`spec/services.md`,
//! "Requests to the outside"). Each service of the slice has an HTTP proxy
//! of its own, which variables that most HTTP libraries read tell it of
//! ([`ServiceGate::outside`]). Behind the proxy the gate answers each
//! request by its own URL, as it does a call to a service.
//!
//! The proxy accepts every tunnel, answers in the host's name with a
//! certificate of Spul's own, and refuses once it has read the request. Of
//! a tunnel in an open world it reads nothing, as the client may trust only
//! the host's own certificate, or speak something else than HTTP.

use std::{
    collections::BTreeMap,
    io::Cursor,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};

use http_body_util::{BodyExt, Limited};
use hyper::{
    body::Incoming,
    header::{HeaderMap, HeaderValue, PROXY_AUTHORIZATION},
    upgrade::OnUpgrade,
    Request, Response, Uri,
};
use hyper_util::{client::proxy::matcher::Matcher, rt::TokioIo};
use spul_protocol::tool::ToolResult;
use tokio::{io::AsyncReadExt, net::TcpStream};
use tokio_rustls::TlsAcceptor;

use super::{
    exchange, respond, Answer, Asked, Body, Call, Closed, OpenCall, Origin, ServiceGate, Shared,
    Target, Trouble, MAX_BODY,
};
use crate::{
    authority::Authority,
    internet::{Host, Internet, Io},
};

/// What the gates of one daemon share to answer for other hosts, and to
/// reach them where the world lets a request pass.
#[derive(Debug)]
pub struct Outside {
    authority: Arc<Authority>,
    internet: Internet,
}

/// The hosts a service reaches without the proxy: its own machine.
const NOT_THROUGH_IT: &str = "localhost,127.0.0.1,::1,[::1]";

/// How a TLS connection starts.
const TLS_HANDSHAKE: u8 = 0x16;

impl Outside {
    /// Makes a new certificate, and reaches other hosts as the machine's
    /// own settings say.
    pub fn new() -> ToolResult<Outside> {
        let authority = Arc::new(Authority::new()?);
        let internet = Internet::new(Matcher::from_system(), authority.trusted());
        Ok(Outside::with(authority, internet))
    }

    /// Answers with `authority`'s certificates, and reaches other hosts
    /// through `internet`.
    pub fn with(authority: Arc<Authority>, internet: Internet) -> Outside {
        Outside {
            authority,
            internet,
        }
    }

    /// Asks the real host.
    pub(super) async fn forward(&self, asked: &Asked, host: &Host) -> Result<Answer, Trouble> {
        let way = self.internet.reach(host).await.map_err(Trouble::Outside)?;
        let mut headers = HeaderMap::new();
        let own = || HeaderValue::from_str(&host.authority()).ok();
        if let Some(host) = asked.host.clone().or_else(own) {
            headers.insert("host", host);
        }
        let whole = match way.proxy {
            Some(auth) => {
                headers.extend(auth.map(|auth| (PROXY_AUTHORIZATION, auth)));
                format!("{}{}", host.origin(), asked.path)
            }
            None => asked.path.clone(),
        };
        let failed = |e: hyper::Error| Trouble::Outside(format!("{}: {e}", host.name));
        exchange(way.io, asked, &whole, headers, failed).await
    }
}

impl ServiceGate {
    /// The variables that send `from`'s requests to other hosts through the
    /// world. `None` when `from` is not in the slice, or the gate has no
    /// [`Outside`].
    pub fn outside(&self, from: &str) -> ToolResult<Option<BTreeMap<String, String>>> {
        let outside = self.shared.options.outside.as_ref();
        let (Some(outside), Some(proxy)) = (outside, self.proxies.get(from)) else {
            return Ok(None);
        };
        let mut vars = BTreeMap::new();
        for (name, value) in [
            ("HTTP_PROXY", proxy.as_str()),
            ("HTTPS_PROXY", proxy),
            ("NO_PROXY", NOT_THROUGH_IT),
        ] {
            vars.insert(name.to_owned(), value.to_owned());
            vars.insert(name.to_ascii_lowercase(), value.to_owned());
        }
        vars.insert("NODE_USE_ENV_PROXY".into(), "1".into());
        if self.shared.lock().gate.is_open() {
            vars.insert("SPUL_OUTSIDE".into(), "open".into());
            return Ok(Some(vars));
        }
        let file = outside.authority.file()?.to_string_lossy().into_owned();
        for name in [
            "NODE_EXTRA_CA_CERTS",
            "SSL_CERT_FILE",
            "REQUESTS_CA_BUNDLE",
            "CURL_CA_BUNDLE",
        ] {
            vars.insert(name.into(), file.clone());
        }
        Ok(Some(vars))
    }

    /// Records a connection of `service` to another machine that did not
    /// pass the gate and that its probe refused, as a refused request.
    pub fn blocked(&self, service: &str, host: &str, port: u16) {
        self.shared.unreadable(service, &there(host, port));
    }
}

/// The host at `name` and `port`, before anything says what it speaks.
fn there(name: &str, port: u16) -> Host {
    let name = name.trim_start_matches('[').trim_end_matches(']');
    Host {
        https: port == 443,
        name: name.to_ascii_lowercase(),
        port,
    }
}

/// The host a request to the proxy names, or `None` when it names none.
fn named(uri: &Uri, https: bool) -> Option<Host> {
    let usual = if https { 443 } else { 80 };
    let name = uri.host().filter(|name| !name.is_empty())?;
    Some(Host {
        https,
        ..there(name, uri.port_u16().unwrap_or(usual))
    })
}

/// A tunnel a service asked for, until the first request in it is here.
/// Its service is at work for as long.
pub(super) struct Opening {
    shared: Arc<Shared>,
    id: u64,
}

impl Opening {
    fn new(shared: &Arc<Shared>, from: &str, host: &Host) -> Opening {
        let mut state = shared.lock();
        state.tunnelled += 1;
        let id = state.tunnelled;
        let open = OpenCall {
            request: format!("t{id}"),
            from: from.to_owned(),
            to: host.authority(),
            method: "CONNECT".into(),
            url: host.origin(),
            periodic: false,
            trace_id: None,
            held: None,
            queued: false,
            redirected: false,
        };
        state.tunnels.insert(id, open);
        drop(state);
        shared.notify();
        Opening {
            shared: shared.clone(),
            id,
        }
    }
}

impl Drop for Opening {
    fn drop(&mut self) {
        self.shared.lock().tunnels.remove(&self.id);
        self.shared.notify();
    }
}

/// What becomes of a connection once the client has heard that its tunnel
/// is open.
enum Tunnel {
    /// The gate reads what is asked in it.
    Read { opening: Opening, host: Host },
    /// Passed on unread.
    Unread(Box<dyn Io>),
}

/// The tunnel a connection asked for, once it did.
type Wanted = Arc<Mutex<Option<(OnUpgrade, Tunnel)>>>;

/// Serves one connection of `from` to its proxy.
pub(super) async fn serve(shared: Arc<Shared>, stream: TcpStream, from: String) {
    let wanted = Wanted::default();
    let service = hyper::service::service_fn(|request| {
        let (shared, from, wanted) = (shared.clone(), from.clone(), wanted.clone());
        async move { proxy(shared, request, from, wanted).await }
    });
    let _ = hyper::server::conn::http1::Builder::new()
        .keep_alive(false)
        .serve_connection(TokioIo::new(stream), service)
        .with_upgrades()
        .await;
    let wanted = wanted.lock().unwrap_or_else(|e| e.into_inner()).take();
    let Some((open, tunnel)) = wanted else {
        return;
    };
    let Ok(open) = open.await else {
        return;
    };
    let mut client = TokioIo::new(open);
    match tunnel {
        Tunnel::Read { opening, host } => read(shared, client, from, host, opening).await,
        Tunnel::Unread(mut there) => {
            let _ = tokio::io::copy_bidirectional(&mut client, &mut there).await;
        }
    }
}

/// An answer of the proxy's own, which is no host's.
fn says(status: u16, text: &str) -> Response<Body> {
    let body = text.to_owned().into();
    let headers = HeaderMap::new();
    let answer = Answer {
        status,
        headers,
        body,
    };
    respond("GET", answer)
}

async fn proxy(
    shared: Arc<Shared>,
    mut request: Request<Incoming>,
    from: String,
    wanted: Wanted,
) -> Result<Response<Body>, Closed> {
    if request.method() != hyper::Method::CONNECT {
        let https = request.uri().scheme_str() == Some("https");
        let Some(host) = named(request.uri(), https) else {
            return Ok(says(400, "This is Spul's proxy: ask it for a whole URL."));
        };
        return shared.asked_outside(request, from, host, None).await;
    }
    let Some(host) = named(request.uri(), true) else {
        return Ok(says(400, "A tunnel needs a host and a port."));
    };
    let host = there(&host.name, host.port);
    let open = shared.lock().gate.is_open();
    let tunnel = if open || host.is_here() {
        let reached = shared.outside().internet.tunnel(&host).await;
        if !host.is_here() {
            shared.passed(&from, &host, reached.as_ref().err());
        }
        match reached {
            Ok(there) => Tunnel::Unread(there),
            Err(why) => return Ok(says(502, &why)),
        }
    } else {
        let opening = Opening::new(&shared, &from, &host);
        Tunnel::Read { opening, host }
    };
    let upgrade = hyper::upgrade::on(&mut request);
    *wanted.lock().unwrap_or_else(|e| e.into_inner()) = Some((upgrade, tunnel));
    Ok(says(200, ""))
}

/// Reads the request in a tunnel to `host`, and answers it.
async fn read(
    shared: Arc<Shared>,
    mut client: impl Io + 'static,
    from: String,
    mut host: Host,
    opening: Opening,
) {
    let mut first = [0];
    // One the client closes unused asked nothing.
    if !matches!(client.read(&mut first).await, Ok(1)) {
        return;
    }
    let (rest, write) = tokio::io::split(client);
    let client = tokio::io::join(Cursor::new(first).chain(rest), write);
    host.https = first[0] == TLS_HANDSHAKE;
    if !host.https {
        return converse(shared, client, from, host, opening).await;
    }
    let answers = shared.outside().authority.answers_as(&host.name);
    let secured = match answers {
        Ok(answers) => TlsAcceptor::from(answers).accept(client).await,
        Err(e) => {
            shared.lock().report.tool_errors.push(e.to_string());
            return;
        }
    };
    match secured {
        Ok(client) => converse(shared, client, from, host, opening).await,
        Err(e) if in_tls(&e) => shared.unreadable(&from, &host),
        // Its client went away.
        Err(_) => {}
    }
}

/// Whether TLS itself failed, and not the connection under it.
fn in_tls(error: &(dyn std::error::Error + 'static)) -> bool {
    let mut next = Some(error);
    while let Some(error) = next {
        if error.is::<rustls::Error>() {
            return true;
        }
        // The source of an `io::Error` is that of the error it holds.
        let held = error.downcast_ref::<std::io::Error>();
        let held = held.and_then(std::io::Error::get_ref);
        if held.is_some_and(|held| held.is::<rustls::Error>()) {
            return true;
        }
        next = error.source();
    }
    false
}

/// Takes the one request a client sends over `client`, as any other
/// connection to the gate takes one.
async fn converse(
    shared: Arc<Shared>,
    client: impl Io + 'static,
    from: String,
    host: Host,
    opening: Opening,
) {
    let opening = Arc::new(Mutex::new(Some(opening)));
    let heard = Arc::new(AtomicBool::new(false));
    let service = hyper::service::service_fn(|request| {
        heard.store(true, Ordering::SeqCst);
        let opening = opening.lock().unwrap_or_else(|e| e.into_inner()).take();
        let (shared, from, host) = (shared.clone(), from.clone(), host.clone());
        async move { shared.asked_outside(request, from, host, opening).await }
    });
    let served = hyper::server::conn::http1::Builder::new()
        .keep_alive(false)
        .serve_connection(TokioIo::new(client), service)
        .await;
    if let Err(e) = served {
        if !heard.load(Ordering::SeqCst) && (e.is_parse() || in_tls(&e)) {
            shared.unreadable(&from, &host);
        }
    }
}

impl Shared {
    pub(super) fn outside(&self) -> &Outside {
        let outside = self.options.outside.as_ref();
        outside.expect("only a gate with an outside has proxies")
    }

    /// Answers a request of `from` to `host`, whose tunnel, if it came in
    /// one, is no longer waited for once it is a call.
    async fn asked_outside(
        &self,
        request: Request<Incoming>,
        from: String,
        host: Host,
        opening: Option<Opening>,
    ) -> Result<Response<Body>, Closed> {
        if host.is_here() {
            return self.pass(request, host).await;
        }
        let service = !host.https && host.port == 80 && host.name != from;
        let target = if service && self.options.services.contains_key(&host.name) {
            Target::service(&host.name)
        } else {
            Target {
                to: host.authority(),
                base: host.origin(),
                outside: Some(host),
            }
        };
        self.serve(request, from, target, opening).await
    }

    /// Passes on, unrecorded, a request to this machine that came through the
    /// proxy all the same.
    async fn pass(&self, request: Request<Incoming>, host: Host) -> Result<Response<Body>, Closed> {
        let (parts, body) = request.into_parts();
        let body = Limited::new(body, MAX_BODY).collect().await;
        let asked = Asked {
            to: host.authority(),
            host: parts.headers.get("host").cloned(),
            method: parts.method.as_str().to_owned(),
            path: parts
                .uri
                .path_and_query()
                .map_or("/", |p| p.as_str())
                .into(),
            headers: parts.headers,
            body: body.map_err(|_| Closed)?.to_bytes(),
            outside: None,
        };
        let answer = self.outside().forward(&asked, &host).await;
        answer
            .map(|answer| respond(&asked.method, answer))
            .map_err(|_| Closed)
    }

    /// Records a connection to `host` with nothing in it that Spul can
    /// read, as a refused request.
    fn unreadable(&self, from: &str, host: &Host) {
        let mut call = self.connection(from, host);
        call.told_request();
        call.refused();
    }

    /// Records a tunnel to `host` that is passed on unread, or why it could
    /// not be.
    fn passed(&self, from: &str, host: &Host, failed: Option<&String>) {
        let mut call = self.connection(from, host);
        call.told_request();
        match failed {
            Some(why) => call.failed(why),
            None => call.opened(),
        }
    }

    fn connection(&self, from: &str, host: &Host) -> Call<'_> {
        let origin = Origin::process(format!("service:{from}"));
        let url = format!("tcp://{}", host.authority());
        Call::open(self, from, &host.authority(), "CONNECT", url, origin)
    }
}
