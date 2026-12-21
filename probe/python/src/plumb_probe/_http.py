"""What the probe sees of the service's HTTP traffic.

Each request a ``http.server`` handler (and so ``wsgiref``'s) serves is
work until it has been answered, and is recorded when received and when
answered. The request's ``traceparent`` is kept in a ``ContextVar`` while
it is served, and added to every call the service makes meanwhile through
``http.client`` (which ``urllib.request``, ``urllib3`` and ``requests``
use), each of which is work until its response arrives.
"""

import contextvars
import http.client
import http.server
import re
import wsgiref.simple_server

_TRACEPARENT = re.compile(r"^([0-9a-f]{2})-([0-9a-f]{32})-([0-9a-f]{16})-([0-9a-f]{2})(-.*)?$")

#: The trace of the request being served, or ``None``.
trace = contextvars.ContextVar("plumb_trace", default=None)


class Trace:
    __slots__ = ("header", "trace_id", "span_id")

    def __init__(self, header, trace_id, span_id):
        self.header = header
        self.trace_id = trace_id
        self.span_id = span_id

    def __eq__(self, other):
        return isinstance(other, Trace) and (self.header, self.trace_id, self.span_id) == (
            other.header,
            other.trace_id,
            other.span_id,
        )

    def __repr__(self):
        return "Trace(%r)" % self.header


def parse_traceparent(value):
    """Reads a ``traceparent`` header, or ``None`` when it is not a valid one."""
    if not isinstance(value, str):
        return None
    header = value.strip()
    m = _TRACEPARENT.match(header.lower())
    if not m:
        return None
    version, trace_id, span_id = m.group(1), m.group(2), m.group(3)
    if version == "ff" or (version == "00" and m.group(5)):
        return None
    if set(trace_id) == {"0"} or set(span_id) == {"0"}:
        return None
    return Trace(header, trace_id, span_id)


def instrument_server(probe):
    """Wraps ``BaseHTTPRequestHandler`` so each request is work, recorded
    and served in its trace. ``probe`` has ``work``, ``record(body, trace)``
    and ``now()`` (milliseconds)."""
    Handler = http.server.BaseHTTPRequestHandler
    parse_request = Handler.parse_request
    send_response_only = Handler.send_response_only
    handle_one_request = Handler.handle_one_request

    def parse(self):
        ok = parse_request(self)
        if ok:
            t = parse_traceparent(self.headers.get("traceparent"))
            method = self.command or "GET"
            path = self.path if self.path.startswith("/") else "/" + self.path
            item = {"kind": "request", "id": "%s %s" % (method, path)}
            if t:
                item["trace_id"] = t.trace_id
            self._plumb = {
                "trace": t,
                "token": trace.set(t),
                "method": method,
                "path": path,
                "started": probe.now(),
                "status": None,
                "end": probe.work.add(item),
            }
            probe.record({"kind": "request", "phase": "received", "method": method, "path": path}, t)
        return ok

    def send_only(self, code, message=None):
        state = getattr(self, "_plumb", None)
        if state is not None and state["status"] is None:
            state["status"] = code
        return send_response_only(self, code, message)

    def finish_request(self):
        """Ends the request's work, and records it answered if it was."""
        state, self._plumb = getattr(self, "_plumb", None), None
        if state is None:
            return
        trace.reset(state["token"])
        status = state["status"]
        if status is not None:
            probe.record(
                {
                    "kind": "request",
                    "phase": "answered",
                    "method": state["method"],
                    "path": state["path"],
                    "status": min(599, max(100, int(status))),
                    "duration_ms": max(0.0, probe.now() - state["started"]),
                },
                state["trace"],
            )
        state["end"]()

    def handle_one(self):
        self._plumb = None
        try:
            return handle_one_request(self)
        finally:
            finish_request(self)

    # wsgiref's handler parses the request itself in handle(), and its
    # status goes out through its ServerHandler.
    WSGIHandler = wsgiref.simple_server.WSGIRequestHandler
    wsgi_handle = WSGIHandler.handle

    def handle_wsgi(self):
        self._plumb = None
        try:
            return wsgi_handle(self)
        finally:
            finish_request(self)

    ServerHandler = wsgiref.simple_server.ServerHandler
    send_preamble = ServerHandler.send_preamble

    def preamble(self):
        state = getattr(getattr(self, "request_handler", None), "_plumb", None)
        if state is not None and state["status"] is None and self.status:
            try:
                state["status"] = int(str(self.status).split(" ", 1)[0])
            except ValueError:
                pass
        return send_preamble(self)

    WSGIHandler.handle = handle_wsgi
    ServerHandler.send_preamble = preamble
    Handler.parse_request = parse
    Handler.send_response_only = send_only
    Handler.handle_one_request = handle_one


def instrument_client(probe):
    """Wraps ``http.client.HTTPConnection``: adds the trace's
    ``traceparent`` to each request made while serving one (unless it has
    its own), and makes each request work until its response arrives."""
    Conn = http.client.HTTPConnection
    putrequest = Conn.putrequest
    putheader = Conn.putheader
    endheaders = Conn.endheaders
    getresponse = Conn.getresponse
    close = Conn.close

    def finish(self):
        # One connection serves one call at a time, so no lock: a lock would
        # be copied, perhaps held, into a forked child.
        end = getattr(self, "_plumb_end", None)
        self._plumb_end = None
        if end:
            end()

    def put_request(self, method, url, *args, **kwargs):
        finish(self)
        self._plumb_call = {"method": method, "url": url, "traced": False}
        return putrequest(self, method, url, *args, **kwargs)

    def put_header(self, header, *values):
        call = getattr(self, "_plumb_call", None)
        if call is not None and str(header).lower() == "traceparent":
            call["traced"] = True
        return putheader(self, header, *values)

    def end_headers(self, *args, **kwargs):
        call = getattr(self, "_plumb_call", None)
        t = trace.get()
        if call is not None:
            if t is not None and not call["traced"]:
                putheader(self, "traceparent", t.header)
            url = call["url"]
            if not url.startswith(("http://", "https://")):
                scheme = "https" if isinstance(self, getattr(http.client, "HTTPSConnection", ())) else "http"
                host = "[%s]" % self.host if ":" in self.host else self.host
                url = "%s://%s:%s%s" % (scheme, host, self.port, url)
            item = {"kind": "message", "id": "%s %s" % (call["method"], url)}
            if t is not None:
                item["trace_id"] = t.trace_id
            self._plumb_call = None
            self._plumb_end = probe.work.add(item)
        try:
            return endheaders(self, *args, **kwargs)
        except BaseException:
            finish(self)
            raise

    def get_response(self):
        try:
            return getresponse(self)
        finally:
            finish(self)

    def close_(self):
        finish(self)
        return close(self)

    Conn.putrequest = put_request
    Conn.putheader = put_header
    Conn.endheaders = end_headers
    Conn.getresponse = get_response
    Conn.close = close_
