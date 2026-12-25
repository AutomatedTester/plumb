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

use std::{collections::BTreeMap, sync::Arc};

use async_trait::async_trait;
use http_body_util::{BodyExt, Limited};
use hyper::{
    body::Incoming,
    header::{HeaderMap, HeaderValue, PROXY_AUTHORIZATION},
    Request, Response,
};
use hyper_util::client::proxy::matcher::Matcher;
use rustls::ServerConfig;
use spul_protocol::tool::ToolResult;

use super::{
    exchange, respond, Answer, Asked, Body, Call, OpenCall, Origin, ServiceGate, Shared, Target,
    Trouble, MAX_BODY,
};
use crate::{
    authority::Authority,
    internet::{Host, Internet},
    proxy::{there, Answers, Closed, Tunnel},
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
}

/// What a connection to another machine is called, of which Spul reads no
/// request.
pub fn connection_url(host: &str, port: u16) -> String {
    format!("tcp://{}", there(host, port).authority())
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

/// The proxy of one service.
pub(super) struct Proxy {
    pub shared: Arc<Shared>,
    pub from: String,
}

#[async_trait]
impl Answers for Proxy {
    type Body = Body;
    type Opening = Opening;

    async fn tunnel(&self, host: &Host) -> Tunnel<Opening> {
        let open = self.shared.lock().gate.is_open();
        if !open && !host.is_here() {
            return Tunnel::Read(Opening::new(&self.shared, &self.from, host));
        }
        let reached = self.shared.outside().internet.tunnel(host).await;
        if !host.is_here() {
            let failed = reached.as_ref().err();
            self.shared.passed(&self.from, host, failed);
        }
        match reached {
            Ok(there) => Tunnel::Unread(there),
            Err(why) => Tunnel::None(why),
        }
    }

    async fn answer(
        &self,
        request: Request<Incoming>,
        host: Host,
        opening: Option<Opening>,
    ) -> Result<Response<Body>, Closed> {
        let from = self.from.clone();
        self.shared
            .asked_outside(request, from, host, opening)
            .await
    }

    fn answers_as(&self, host: &Host) -> Option<Arc<ServerConfig>> {
        match self.shared.outside().authority.answers_as(&host.name) {
            Ok(config) => Some(config),
            Err(e) => {
                self.shared.lock().report.tool_errors.push(e.to_string());
                None
            }
        }
    }

    fn unreadable(&self, host: &Host) {
        self.shared.unreadable(&self.from, host);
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
        let url = connection_url(&host.name, host.port);
        Call::open(self, from, &host.authority(), "CONNECT", url, origin)
    }
}
