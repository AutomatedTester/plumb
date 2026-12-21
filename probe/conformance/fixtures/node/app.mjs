// The conformance suite's service in Node.js. Every probe's fixture answers
// the same paths the same way (see fixtures/README.md); this one knows
// nothing of Plumb beyond the probe's optional `__plumbService` global.

import http from "node:http";

const declared = new Map();

function declare(id) {
  const api = globalThis.__plumbService;
  return api ? api.declare(id) : () => {};
}

function send(res, status, body, type = "text/plain") {
  res.writeHead(status, { "content-type": type });
  res.end(body);
}

const server = http.createServer((req, res) => {
  const url = new URL(req.url, "http://fixture");
  const q = (name) => url.searchParams.get(name) ?? "";
  switch (url.pathname) {
    case "/hello":
      return send(res, 200, "hello");
    case "/status":
      return send(res, Number(q("code")), "status");
    case "/later":
      setTimeout(() => send(res, 200, `later ${q("ms")}`), Number(q("ms")));
      return;
    case "/now":
      return send(res, 200, JSON.stringify({ now: Date.now(), monotonic: performance.now() }), "application/json");
    case "/random":
      return send(res, 200, JSON.stringify({ random: Math.random() }), "application/json");
    case "/call": {
      // fetch for /call, http.get for /call?via=http.
      const target = q("url");
      if (q("via") === "http") {
        http
          .get(target, (up) => {
            let body = "";
            up.setEncoding("utf8");
            up.on("data", (c) => (body += c));
            up.on("end", () => send(res, 200, body));
          })
          .on("error", (e) => send(res, 502, String(e)));
        return;
      }
      fetch(target).then(
        (up) => up.text().then((body) => send(res, 200, body)),
        (e) => send(res, 502, String(e)),
      );
      return;
    }
    case "/declare":
      declared.set(q("id"), declare(q("id")));
      return send(res, 200, "declared");
    case "/end":
      declared.get(q("id"))?.();
      declared.delete(q("id"));
      return send(res, 200, "ended");
    default:
      return send(res, 404, "no such path");
  }
});

server.listen(Number(process.env.PORT ?? 0), "127.0.0.1", () => {
  console.log(`listening ${server.address().port}`);
});
