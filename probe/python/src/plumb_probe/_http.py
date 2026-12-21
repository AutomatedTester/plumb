"""What the probe sees of the service's HTTP traffic.

Each request a ``http.server`` handler (and so ``wsgiref``'s) serves is
work until it has been answered, and is recorded when received and when
answered. The request's ``traceparent`` is kept in a ``ContextVar`` while
it is served, and added to every call the service makes meanwhile through
``http.client`` (which ``urllib.request``, ``urllib3`` and ``requests``
use), each of which is work until its response arrives.

aiohttp is instrumented the same way, when it is imported (it need not be
installed): each request its server handles, and each call a
``ClientSession`` makes. aiohttp runs each request in a task of its own, so
the ``ContextVar`` keeps the trace for that request alone.
"""

import contextvars
import http.client
import http.server
import importlib.abc
import re
import sys
import warnings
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


def _path(path):
    return path if path.startswith("/") else "/" + path


def instrument_aiohttp(probe):
    """Instruments aiohttp's server and client now if aiohttp is imported,
    or as soon as it is."""
    after_import("aiohttp.web_protocol", lambda module: _instrument_aiohttp_server(probe, module))
    after_import("aiohttp.client", lambda module: _instrument_aiohttp_client(probe, module))


class _Served:
    """One request an aiohttp server is serving: work until it is answered."""

    __slots__ = ("probe", "trace", "method", "path", "started", "end", "in_handler")

    def __init__(self, probe, t, method, path):
        self.probe = probe
        self.trace = t
        self.method = method
        self.path = path
        self.started = probe.now()
        item = {"kind": "request", "id": "%s %s" % (method, path)}
        if t:
            item["trace_id"] = t.trace_id
        self.end = probe.work.add(item)
        self.in_handler = True
        probe.record({"kind": "request", "phase": "received", "method": method, "path": path}, t)

    def answered(self, status):
        """Records it answered with ``status`` (or not, for ``None``) and
        ends its work, once."""
        end, self.end = self.end, None
        if end is None:
            return
        if status is not None:
            self.probe.record(
                {
                    "kind": "request",
                    "phase": "answered",
                    "method": self.method,
                    "path": self.path,
                    "status": min(599, max(100, int(status))),
                    "duration_ms": max(0.0, self.probe.now() - self.started),
                },
                self.trace,
            )
        end()


def _instrument_aiohttp_server(probe, web_protocol):
    """Wraps ``RequestHandler._handle_request``, which runs one request's
    handler and writes its response, in the request's own task. A response
    the handler sends itself (a WebSocket, a stream) is answered once its
    headers have gone: the service is not busy for as long as it stays
    open."""
    import aiohttp.web_response

    Handler = web_protocol.RequestHandler
    handle_request = Handler._handle_request
    StreamResponse = aiohttp.web_response.StreamResponse
    prepare = StreamResponse.prepare

    async def handle(self, request, *args, **kwargs):
        t = parse_traceparent(request.headers.get("traceparent"))
        served = _Served(probe, t, request.method or "GET", _path(request.raw_path or "/"))
        token = trace.set(t)
        args = list(args)
        if len(args) >= 2 and callable(args[1]):
            # (start_time, request_handler): notes when the handler returns.
            request_handler = args[1]

            async def run_handler(req):
                try:
                    return await request_handler(req)
                finally:
                    served.in_handler = False

            args[1] = run_handler
        try:
            request._plumb = served
        except AttributeError:
            pass
        status = None
        try:
            result = await handle_request(self, request, *args, **kwargs)
            status = getattr(result[0], "status", None)
            return result
        finally:
            trace.reset(token)
            served.answered(status)

    async def prepare_(self, request):
        result = await prepare(self, request)
        served = getattr(request, "_plumb", None)
        if served is not None and (served.in_handler or self.status == 101):
            served.answered(self.status)
        return result

    Handler._handle_request = handle
    StreamResponse.prepare = prepare_


def _has_traceparent(headers):
    if not headers:
        return False
    names = headers.keys() if hasattr(headers, "keys") else (pair[0] for pair in headers)
    return any(str(name).lower() == "traceparent" for name in names)


def _instrument_aiohttp_client(probe, client):
    """Wraps ``ClientSession._request``, which every call goes through: adds
    the trace's ``traceparent`` unless the call or the session has one, and
    makes the call work until its response arrives."""
    import multidict
    import yarl

    Session = client.ClientSession
    request = Session._request

    async def call(self, method, str_or_url, *args, **kwargs):
        t = trace.get()
        if t is not None and not _has_traceparent(self.headers):
            given = kwargs.get("headers")
            # Read once: the headers may be an iterator.
            headers = multidict.CIMultiDict(given) if given else multidict.CIMultiDict()
            if "traceparent" not in headers:
                headers["traceparent"] = t.header
            kwargs["headers"] = headers
        try:
            url = self._build_url(str_or_url) if hasattr(self, "_build_url") else yarl.URL(str_or_url)
            url = str(url.with_user(None))
        except Exception:  # noqa: BLE001 - aiohttp itself reports a bad URL
            url = str(str_or_url)
        item = {"kind": "message", "id": "%s %s" % (str(method).upper(), url)}
        if t is not None:
            item["trace_id"] = t.trace_id
        end = probe.work.add(item)
        try:
            return await request(self, method, str_or_url, *args, **kwargs)
        finally:
            end()

    Session._request = call


class _AfterImport(importlib.abc.MetaPathFinder):
    """Runs a function on a module once it has been imported."""

    def __init__(self):
        self.hooks = {}

    def find_spec(self, name, path=None, target=None):
        # The hook stays until the module has run: looking for a module
        # does not import it, and an import can fail and be tried again.
        hook = self.hooks.get(name)
        if hook is None or name in sys.modules:
            return None
        for finder in sys.meta_path:
            find = getattr(finder, "find_spec", None)
            if finder is self or find is None:
                continue
            spec = find(name, path, target)
            if spec is not None:
                break
        else:
            return None
        if spec.loader is None or not hasattr(spec.loader, "exec_module"):
            return spec
        spec.loader = _HookedLoader(spec.loader, hook)
        return spec


class _HookedLoader(importlib.abc.Loader):
    def __init__(self, loader, hook):
        self._loader = loader
        self._hook = hook

    def __getattr__(self, name):
        return getattr(self._loader, name)

    def create_module(self, spec):
        return self._loader.create_module(spec)

    def exec_module(self, module):
        self._loader.exec_module(module)
        if _after_import is not None and _after_import.hooks.get(module.__name__) is self._hook:
            del _after_import.hooks[module.__name__]
            _run_hook(self._hook, module)


_after_import = None


def _run_hook(hook, module):
    try:
        hook(module)
    except Exception as e:  # noqa: BLE001 - the service runs on uninstrumented
        try:
            warnings.warn("the Plumb service probe could not instrument %s: %s" % (module.__name__, e))
        except Exception:  # noqa: BLE001 - warnings may be errors
            pass


def after_import(name, hook):
    """Calls ``hook(module)`` with module ``name`` now if it is imported, or
    once it is."""
    global _after_import
    module = sys.modules.get(name)
    if module is not None:
        _run_hook(hook, module)
        return
    if _after_import is None:
        _after_import = _AfterImport()
        sys.meta_path.insert(0, _after_import)
    _after_import.hooks[name] = hook
