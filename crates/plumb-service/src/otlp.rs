//! The receiver of the spans services export (`spec/services.md`, "Spans
//! from OpenTelemetry"): OTLP over HTTP, in protobuf or JSON, at
//! `/otlp/<run>/<service>/v1/traces`. Spans for a run that is not open are
//! dropped.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::io::Read;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use base64::{prelude::BASE64_STANDARD, Engine};
use http_body_util::{BodyExt, Full};
use hyper::body::{Bytes, Incoming};
use hyper::header::{HeaderMap, HeaderName, CONTENT_ENCODING, CONTENT_TYPE};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use plumb_protocol::timeline::{Origin, SpanBody, SpanKind, SpanStatus, SpanStatusCode};
use plumb_protocol::tool::{ToolError, ToolResult};
use prost::Message;
use serde_json::{json, Map, Value};
use tokio::net::TcpListener;
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};
use tokio::task::{AbortHandle, JoinSet};

/// The largest body an exporter may send, before it is decompressed and
/// after.
pub const MAX_BODY: usize = 4 << 20;

/// Variables that would undo the ones [`Receiver::variables`] sets, or stop a
/// service following the trace it is sent, so it must not inherit them from
/// Plumb's own environment.
pub const OVERRIDES: [&str; 9] = [
    "OTEL_SDK_DISABLED",
    "OTEL_TRACES_SAMPLER_ARG",
    "OTEL_EXPORTER_OTLP_TRACES_ENDPOINT",
    "OTEL_EXPORTER_OTLP_TRACES_PROTOCOL",
    "OTEL_EXPORTER_OTLP_COMPRESSION",
    "OTEL_EXPORTER_OTLP_TRACES_COMPRESSION",
    "OTEL_PROPAGATORS",
    // With a configuration file an SDK reads no other variable.
    "OTEL_CONFIG_FILE",
    "OTEL_EXPERIMENTAL_CONFIG_FILE",
];

/// A span a service exported, for the span stream.
#[derive(Debug, Clone, PartialEq)]
pub struct Span {
    pub service: String,
    /// `service:<service>`, and the span's own ids.
    pub origin: Origin,
    pub body: SpanBody,
}

/// Where each open run's spans go, by its id.
type Runs = Arc<Mutex<HashMap<String, UnboundedSender<Span>>>>;

fn lock(runs: &Runs) -> MutexGuard<'_, HashMap<String, UnboundedSender<Span>>> {
    runs.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The receiver. Dropping it stops it.
pub struct Receiver {
    addr: SocketAddr,
    runs: Runs,
    accepting: AbortHandle,
}

impl fmt::Debug for Receiver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Receiver({})", self.addr)
    }
}

impl Drop for Receiver {
    fn drop(&mut self) {
        self.accepting.abort();
    }
}

/// A run whose spans are wanted. Dropping it closes the run: spans that
/// arrive from then on are dropped.
pub struct OpenRun {
    id: String,
    spans: UnboundedSender<Span>,
    runs: Runs,
}

impl fmt::Debug for OpenRun {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "OpenRun({})", self.id)
    }
}

impl Drop for OpenRun {
    fn drop(&mut self) {
        let mut runs = lock(&self.runs);
        // The run may have been opened again since.
        if runs
            .get(&self.id)
            .is_some_and(|s| s.same_channel(&self.spans))
        {
            runs.remove(&self.id);
        }
    }
}

impl Receiver {
    /// Listens on a free port of this machine only.
    pub async fn start() -> ToolResult<Receiver> {
        let io = |e: std::io::Error| ToolError::Internal(format!("the OTLP receiver: {e}"));
        let listener = TcpListener::bind("127.0.0.1:0").await.map_err(io)?;
        let addr = listener.local_addr().map_err(io)?;
        let runs = Runs::default();
        let accepting = tokio::spawn(accept(listener, runs.clone())).abort_handle();
        Ok(Receiver {
            addr,
            runs,
            accepting,
        })
    }

    /// Opens `run`. Each span its services export comes out of the channel,
    /// in the order they arrive, until the [`OpenRun`] is dropped; those that
    /// arrived before then can still be read, and then the channel ends.
    pub fn open(&self, run: &str) -> (OpenRun, UnboundedReceiver<Span>) {
        let (spans, arrived) = mpsc::unbounded_channel();
        lock(&self.runs).insert(run.to_owned(), spans.clone());
        let open = OpenRun {
            id: run.to_owned(),
            spans,
            runs: self.runs.clone(),
        };
        (open, arrived)
    }

    /// The endpoint `service`'s SDK exports to. The service is in the path
    /// because its `service.name` is its own to choose, and need not be the
    /// name `plumb.toml` gives it.
    pub fn endpoint(&self, run: &str, service: &str) -> String {
        format!("http://{}/otlp/{run}/{service}", self.addr)
    }

    /// The variables that point `service`'s SDK here and keep every sampled
    /// span coming. A batch of one leaves as soon as its span ends, in every
    /// SDK; a delay would need a timer, and the service's clock may be
    /// stopped.
    pub fn variables(&self, run: &str, service: &str) -> BTreeMap<String, String> {
        [
            ("OTEL_EXPORTER_OTLP_ENDPOINT", &*self.endpoint(run, service)),
            ("OTEL_EXPORTER_OTLP_PROTOCOL", "http/protobuf"),
            ("OTEL_TRACES_EXPORTER", "otlp"),
            ("OTEL_TRACES_SAMPLER", "parentbased_always_on"),
            ("OTEL_BSP_MAX_EXPORT_BATCH_SIZE", "1"),
            ("OTEL_METRICS_EXPORTER", "none"),
            ("OTEL_LOGS_EXPORTER", "none"),
        ]
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .into()
    }
}

async fn accept(listener: TcpListener, runs: Runs) {
    // Dropped with this task, which ends every connection.
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let Ok((stream, _)) = accepted else {
                    // Out of files, say: try again shortly.
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                    continue;
                };
                let runs = runs.clone();
                connections.spawn(async move {
                    let service = service_fn(move |request| {
                        let runs = runs.clone();
                        async move { Ok::<_, std::convert::Infallible>(answer(request, &runs).await) }
                    });
                    // An exporter that goes away mid-request is its own affair.
                    let _ = http1::Builder::new()
                        .serve_connection(TokioIo::new(stream), service)
                        .await;
                });
            }
            Some(_) = connections.join_next() => {}
        }
    }
}

/// The two forms OTLP takes over HTTP.
#[derive(Clone, Copy)]
enum Form {
    Protobuf,
    Json,
}

impl Form {
    fn content_type(self) -> &'static str {
        match self {
            Form::Protobuf => "application/x-protobuf",
            Form::Json => "application/json",
        }
    }
}

type Refusal = (StatusCode, String);

/// The form a request is in, by its content type.
fn form(headers: &HeaderMap) -> Option<Form> {
    match header(headers, CONTENT_TYPE).as_str() {
        "application/x-protobuf" => Some(Form::Protobuf),
        "application/json" => Some(Form::Json),
        _ => None,
    }
}

async fn answer(request: Request<Incoming>, runs: &Runs) -> Response<Full<Bytes>> {
    let form = form(request.headers());
    let content_type = form.map_or("text/plain; charset=utf-8", Form::content_type);
    let (status, body) = match (receive(request, form, runs).await, form) {
        (Ok(body), _) => (StatusCode::OK, body),
        // OTLP refuses with a google.rpc.Status, in the request's form.
        (Err((status, message)), Some(Form::Protobuf)) => {
            let why = Status { message, code: 0 };
            (status, why.encode_to_vec().into())
        }
        (Err((status, message)), Some(Form::Json)) => {
            let why = json!({ "message": message });
            (status, why.to_string().into())
        }
        (Err((status, message)), None) => (status, message.into()),
    };
    let mut response = Response::new(Full::new(body));
    *response.status_mut() = status;
    response.headers_mut().insert(
        CONTENT_TYPE,
        hyper::header::HeaderValue::from_static(content_type),
    );
    response
}

/// Hands on an export's spans, and returns the answer to it.
async fn receive(
    request: Request<Incoming>,
    form: Option<Form>,
    runs: &Runs,
) -> Result<Bytes, Refusal> {
    let refuse = |status, why: &str| Err((status, why.to_owned()));
    let path = request.uri().path().to_owned();
    let parts: Vec<&str> = path.split('/').collect();
    let ["", "otlp", run, service, "v1", "traces"] = parts[..] else {
        return refuse(StatusCode::NOT_FOUND, "Plumb takes only traces here");
    };
    // The names plumb.toml allows, and so the processes a timeline does.
    let named = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || "_-".contains(c);
    if !service.starts_with(|c: char| c.is_ascii_lowercase()) || !service.chars().all(named) {
        return refuse(StatusCode::NOT_FOUND, "no service has that name");
    }
    if request.method() != Method::POST {
        return refuse(StatusCode::METHOD_NOT_ALLOWED, "traces are sent with POST");
    }
    let headers = request.headers();
    let Some(form) = form else {
        let why = "OTLP is sent as application/x-protobuf or application/json";
        return refuse(StatusCode::UNSUPPORTED_MEDIA_TYPE, why);
    };
    let gzip = match header(headers, CONTENT_ENCODING).as_str() {
        "" | "identity" => false,
        "gzip" => true,
        other => {
            let why = format!("Plumb reads gzip or plain bodies, not {other:?}");
            return Err((StatusCode::UNSUPPORTED_MEDIA_TYPE, why));
        }
    };
    let body = read(request.into_body()).await?;
    let to = lock(runs).get(run).cloned();
    let service = service.to_owned();
    // A large body takes a while to read: not on a thread others wait for.
    let read = tokio::task::spawn_blocking(move || {
        let export = decode(form, gzip, body)?;
        let mut rejected = 0;
        let mut spans = Vec::new();
        for span in export.spans() {
            match span.received(&service) {
                Some(span) => spans.push(span),
                None => rejected += 1,
            }
        }
        Ok((spans, rejected))
    });
    let (spans, rejected) = read
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;
    // Under the lock, so that none is sent once the run has closed.
    let runs = lock(runs);
    if let Some(to) = to.filter(|to| runs.get(run).is_some_and(|now| now.same_channel(to))) {
        for span in spans {
            let _ = to.send(span);
        }
    }
    Ok(reply(form, rejected))
}

fn decode(form: Form, gzip: bool, body: Vec<u8>) -> Result<Export, Refusal> {
    let body = if gzip { gunzip(&body)? } else { body };
    match form {
        Form::Protobuf => Export::decode(&body[..]).map_err(|e| e.to_string()),
        Form::Json => serde_json::from_slice(&body)
            .map_err(|e| e.to_string())
            .and_then(|v| Export::from_json(&v)),
    }
    .map_err(|e| (StatusCode::BAD_REQUEST, format!("not an OTLP trace: {e}")))
}

/// A header's value in lower case, without its parameters; empty when it is
/// not there.
fn header(headers: &HeaderMap, name: HeaderName) -> String {
    let value = headers.get(name).and_then(|v| v.to_str().ok());
    let value = value.unwrap_or_default().split(';').next();
    value.unwrap_or_default().trim().to_ascii_lowercase()
}

fn too_large() -> Refusal {
    let why = format!("a trace may be at most {MAX_BODY} bytes");
    (StatusCode::PAYLOAD_TOO_LARGE, why)
}

/// The whole body. One that is too large is read to its end all the same,
/// without keeping it, so that the exporter hears why it was refused.
async fn read(mut body: Incoming) -> Result<Vec<u8>, Refusal> {
    let mut kept = Vec::new();
    let mut fits = true;
    while let Some(frame) = body.frame().await {
        let frame = frame.map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
        let Ok(data) = frame.into_data() else {
            continue;
        };
        fits = fits && kept.len() + data.len() <= MAX_BODY;
        if fits {
            kept.extend_from_slice(&data);
        } else {
            kept = Vec::new();
        }
    }
    if fits {
        Ok(kept)
    } else {
        Err(too_large())
    }
}

fn gunzip(body: &[u8]) -> Result<Vec<u8>, Refusal> {
    let mut plain = Vec::new();
    flate2::read::MultiGzDecoder::new(body)
        .take(MAX_BODY as u64 + 1)
        .read_to_end(&mut plain)
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("not gzip: {e}")))?;
    if plain.len() > MAX_BODY {
        return Err(too_large());
    }
    Ok(plain)
}

/// An `ExportTraceServiceResponse`: empty unless spans were left out.
fn reply(form: Form, rejected: usize) -> Bytes {
    const WHY: &str = "a span needs a trace id and a span id";
    match (form, rejected) {
        (Form::Json, 0) => "{}".into(),
        (Form::Json, n) => {
            let partial = json!({"rejectedSpans": n.to_string(), "errorMessage": WHY});
            json!({ "partialSuccess": partial }).to_string().into()
        }
        (Form::Protobuf, 0) => Bytes::new(),
        (Form::Protobuf, n) => ExportResponse {
            partial_success: Some(PartialSuccess {
                rejected_spans: n as i64,
                error_message: WHY.into(),
            }),
        }
        .encode_to_vec()
        .into(),
    }
}

// The parts of opentelemetry-proto's messages that Plumb reads, by their
// field numbers. Decoding skips the rest.

/// `ExportTraceServiceRequest`.
#[derive(Clone, PartialEq, Message)]
struct Export {
    #[prost(message, repeated, tag = "1")]
    resource_spans: Vec<ResourceSpans>,
}

#[derive(Clone, PartialEq, Message)]
struct ResourceSpans {
    #[prost(message, repeated, tag = "2")]
    scope_spans: Vec<ScopeSpans>,
}

#[derive(Clone, PartialEq, Message)]
struct ScopeSpans {
    #[prost(message, repeated, tag = "2")]
    spans: Vec<WireSpan>,
}

/// `Span`.
#[derive(Clone, PartialEq, Message)]
struct WireSpan {
    #[prost(bytes = "vec", tag = "1")]
    trace_id: Vec<u8>,
    #[prost(bytes = "vec", tag = "2")]
    span_id: Vec<u8>,
    #[prost(bytes = "vec", tag = "4")]
    parent_span_id: Vec<u8>,
    #[prost(string, tag = "5")]
    name: String,
    #[prost(int32, tag = "6")]
    kind: i32,
    #[prost(fixed64, tag = "7")]
    start_time_unix_nano: u64,
    #[prost(fixed64, tag = "8")]
    end_time_unix_nano: u64,
    #[prost(message, repeated, tag = "9")]
    attributes: Vec<KeyValue>,
    #[prost(message, optional, tag = "15")]
    status: Option<Status>,
}

/// A span's `Status`, and `google.rpc.Status`, whose message has the same
/// number.
#[derive(Clone, PartialEq, Message)]
struct Status {
    #[prost(string, tag = "2")]
    message: String,
    #[prost(int32, tag = "3")]
    code: i32,
}

#[derive(Clone, PartialEq, Message)]
struct KeyValue {
    #[prost(string, tag = "1")]
    key: String,
    #[prost(message, optional, tag = "2")]
    value: Option<AnyValue>,
}

#[derive(Clone, PartialEq, Message)]
struct AnyValue {
    #[prost(oneof = "Any", tags = "1, 2, 3, 4, 5, 6, 7")]
    value: Option<Any>,
}

#[derive(Clone, PartialEq, prost::Oneof)]
enum Any {
    #[prost(string, tag = "1")]
    String(String),
    #[prost(bool, tag = "2")]
    Bool(bool),
    #[prost(int64, tag = "3")]
    Int(i64),
    #[prost(double, tag = "4")]
    Double(f64),
    #[prost(message, tag = "5")]
    Array(ArrayValue),
    #[prost(message, tag = "6")]
    KeyValues(KeyValueList),
    #[prost(bytes, tag = "7")]
    Bytes(Vec<u8>),
}

#[derive(Clone, PartialEq, Message)]
struct ArrayValue {
    #[prost(message, repeated, tag = "1")]
    values: Vec<AnyValue>,
}

#[derive(Clone, PartialEq, Message)]
struct KeyValueList {
    #[prost(message, repeated, tag = "1")]
    values: Vec<KeyValue>,
}

/// `ExportTraceServiceResponse`.
#[derive(Clone, PartialEq, Message)]
struct ExportResponse {
    #[prost(message, optional, tag = "1")]
    partial_success: Option<PartialSuccess>,
}

#[derive(Clone, PartialEq, Message)]
struct PartialSuccess {
    #[prost(int64, tag = "1")]
    rejected_spans: i64,
    #[prost(string, tag = "2")]
    error_message: String,
}

impl Export {
    fn spans(self) -> impl Iterator<Item = WireSpan> {
        self.resource_spans
            .into_iter()
            .flat_map(|r| r.scope_spans)
            .flat_map(|s| s.spans)
    }

    /// Reads OTLP's JSON form: protobuf's, but with ids in hexadecimal.
    fn from_json(v: &Value) -> Result<Export, String> {
        object(v, "the body")?;
        let resource_spans = list(v, "resourceSpans", |r| {
            let scope_spans = list(r, "scopeSpans", |s| {
                let spans = list(s, "spans", WireSpan::from_json)?;
                Ok(ScopeSpans { spans })
            })?;
            Ok(ResourceSpans { scope_spans })
        })?;
        Ok(Export { resource_spans })
    }
}

impl WireSpan {
    fn from_json(v: &Value) -> Result<WireSpan, String> {
        object(v, "a span")?;
        let status = match &v["status"] {
            Value::Null => None,
            status => Some(Status {
                message: text(status, "message")?,
                code: number(status, "code")?,
            }),
        };
        Ok(WireSpan {
            trace_id: hex(v, "traceId")?,
            span_id: hex(v, "spanId")?,
            parent_span_id: hex(v, "parentSpanId")?,
            name: text(v, "name")?,
            kind: number(v, "kind")?,
            start_time_unix_nano: number(v, "startTimeUnixNano")?,
            end_time_unix_nano: number(v, "endTimeUnixNano")?,
            attributes: list(v, "attributes", KeyValue::from_json)?,
            status,
        })
    }

    /// The span as the timeline has it, or `None` without the ids that
    /// place it.
    fn received(self, service: &str) -> Option<Span> {
        let origin = Origin {
            process: format!("service:{service}"),
            trace_id: Some(id(&self.trace_id, 16)?),
            span_id: Some(id(&self.span_id, 8)?),
            parent_span_id: id(&self.parent_span_id, 8),
        };
        let status = self.status.and_then(|s| {
            let code = match s.code {
                1 => SpanStatusCode::Ok,
                2 => SpanStatusCode::Error,
                _ => SpanStatusCode::Unset,
            };
            let message = (!s.message.is_empty()).then_some(s.message);
            // An unset status with nothing to say is no status.
            let says = code != SpanStatusCode::Unset || message.is_some();
            says.then_some(SpanStatus { code, message })
        });
        // An attribute with no value says nothing, and has no form there.
        let attributes: Map<String, Value> = self
            .attributes
            .into_iter()
            .filter_map(|a| Some((a.key, a.value?.attribute()?)))
            .collect();
        Some(Span {
            service: service.to_owned(),
            origin,
            body: SpanBody {
                // OTLP lets a span have none; the timeline does not.
                name: match self.name {
                    name if name.is_empty() => "(unnamed)".into(),
                    name => name,
                },
                kind: match self.kind {
                    2 => SpanKind::Server,
                    3 => SpanKind::Client,
                    4 => SpanKind::Producer,
                    5 => SpanKind::Consumer,
                    _ => SpanKind::Internal,
                },
                start_unix_nano: self.start_time_unix_nano.to_string(),
                end_unix_nano: self.end_time_unix_nano.to_string(),
                status,
                attributes: (!attributes.is_empty()).then_some(attributes),
            },
        })
    }
}

/// An id of `len` bytes in lower-case hexadecimal; all zeros is no id.
fn id(bytes: &[u8], len: usize) -> Option<String> {
    let real = bytes.len() == len && bytes.iter().any(|b| *b != 0);
    real.then(|| bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn map(attributes: Vec<KeyValue>) -> Map<String, Value> {
    let value = |v: Option<AnyValue>| v.map_or(Value::Null, AnyValue::json);
    attributes
        .into_iter()
        .map(|a| (a.key, value(a.value)))
        .collect()
}

impl KeyValue {
    fn from_json(v: &Value) -> Result<KeyValue, String> {
        object(v, "an attribute")?;
        let value = match &v["value"] {
            Value::Null => None,
            value => Some(AnyValue::from_json(value)?),
        };
        Ok(KeyValue {
            key: text(v, "key")?,
            value,
        })
    }
}

impl AnyValue {
    fn from_json(v: &Value) -> Result<AnyValue, String> {
        let fields = object(v, "a value")?;
        let of = |name: &str| fields.get(name).filter(|v| !v.is_null());
        let value = if of("stringValue").is_some() {
            Some(Any::String(text(v, "stringValue")?))
        } else if let Some(b) = of("boolValue") {
            Some(Any::Bool(b.as_bool().ok_or("boolValue is not a boolean")?))
        } else if of("intValue").is_some() {
            Some(Any::Int(number(v, "intValue")?))
        } else if of("doubleValue").is_some() {
            Some(Any::Double(double(&v["doubleValue"])?))
        } else if let Some(array) = of("arrayValue") {
            let values = list(array, "values", AnyValue::from_json)?;
            Some(Any::Array(ArrayValue { values }))
        } else if let Some(pairs) = of("kvlistValue") {
            let values = list(pairs, "values", KeyValue::from_json)?;
            Some(Any::KeyValues(KeyValueList { values }))
        } else if of("bytesValue").is_some() {
            let bytes = BASE64_STANDARD.decode(text(v, "bytesValue")?);
            Some(Any::Bytes(bytes.map_err(|e| format!("bytesValue: {e}"))?))
        } else {
            None
        };
        Ok(AnyValue { value })
    }

    /// The value as `SpanBody` has it: a string, a number or a boolean. A
    /// list or a map is its JSON text, and an integer too large for a JSON
    /// number to hold everywhere is in decimal.
    fn attribute(self) -> Option<Value> {
        const LARGEST: u64 = (1 << 53) - 1;
        match self.json() {
            Value::Null => None,
            v @ (Value::Array(_) | Value::Object(_)) => Some(v.to_string().into()),
            Value::Number(n) if n.as_i64().is_some_and(|i| i.unsigned_abs() > LARGEST) => {
                Some(n.to_string().into())
            }
            v => Some(v),
        }
    }

    /// The value in plain JSON: bytes in base64, and a number JSON has no
    /// form for in words.
    fn json(self) -> Value {
        match self.value {
            None => Value::Null,
            Some(Any::String(s)) => s.into(),
            Some(Any::Bool(b)) => b.into(),
            Some(Any::Int(i)) => i.into(),
            Some(Any::Double(d)) if d.is_finite() => d.into(),
            Some(Any::Double(d)) if d.is_nan() => "NaN".into(),
            Some(Any::Double(d)) if d > 0.0 => "Infinity".into(),
            Some(Any::Double(_)) => "-Infinity".into(),
            Some(Any::Array(a)) => a.values.into_iter().map(AnyValue::json).collect(),
            Some(Any::KeyValues(k)) => map(k.values).into(),
            Some(Any::Bytes(b)) => BASE64_STANDARD.encode(b).into(),
        }
    }
}

fn object<'v>(v: &'v Value, what: &str) -> Result<&'v Map<String, Value>, String> {
    v.as_object()
        .ok_or_else(|| format!("{what} is not an object"))
}

/// A field that lists messages; none when it is not there.
fn list<T>(
    v: &Value,
    name: &str,
    read: impl Fn(&Value) -> Result<T, String>,
) -> Result<Vec<T>, String> {
    match &v[name] {
        Value::Null => Ok(Vec::new()),
        Value::Array(items) => items.iter().map(read).collect(),
        _ => Err(format!("{name} is not a list")),
    }
}

fn text(v: &Value, name: &str) -> Result<String, String> {
    match &v[name] {
        Value::Null => Ok(String::new()),
        Value::String(s) => Ok(s.clone()),
        _ => Err(format!("{name} is not a string")),
    }
}

/// An integer, which JSON's protobuf form writes as a number or, for the
/// large ones, a string; zero when it is not there.
fn number<T: std::str::FromStr + Default>(v: &Value, name: &str) -> Result<T, String> {
    let digits = match &v[name] {
        Value::Null => return Ok(T::default()),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    digits
        .parse()
        .map_err(|_| format!("{name} is not a whole number that fits: {digits}"))
}

fn double(v: &Value) -> Result<f64, String> {
    let parsed = match v {
        Value::Number(n) => n.as_f64(),
        // "NaN", "Infinity" and "-Infinity" are written this way.
        Value::String(s) => s.parse().ok(),
        _ => None,
    };
    parsed.ok_or_else(|| format!("doubleValue is not a number: {v}"))
}

fn hex(v: &Value, name: &str) -> Result<Vec<u8>, String> {
    let digits = text(v, name)?;
    let pairs = digits.as_bytes().chunks(2);
    let bytes: Option<Vec<u8>> = pairs
        .map(|pair| match pair {
            [high, low] => {
                let digit = |b: &u8| (*b as char).to_digit(16);
                Some((digit(high)? * 16 + digit(low)?) as u8)
            }
            _ => None,
        })
        .collect();
    bytes.ok_or_else(|| format!("{name} is not hexadecimal: {digits:?}"))
}
