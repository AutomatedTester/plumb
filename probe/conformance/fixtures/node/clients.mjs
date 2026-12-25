// A Node.js service that asks other machines through the clients that
// libraries bring, each with settings of its own. `GET /<client>?url=U`
// answers with what `U` did, or 502 with the error.

import http from "node:http";
import http2 from "node:http2";
import https, { get as importedGet } from "node:https";
import { readFileSync } from "node:fs";
import net from "node:net";
import tls from "node:tls";
import { Worker } from "node:worker_threads";
import { Agent, request } from "undici";
import WebSocket from "ws";

const ca = readFileSync(process.env.OTHER_CA, "utf8");

const body = (get, url, options) =>
  new Promise((resolve, reject) => {
    get(url, options, (up) => {
      let all = "";
      up.setEncoding("utf8").on("data", (c) => (all += c));
      up.on("end", () => resolve(all));
    }).on("error", reject);
  });

const connected = (socket, on = "connect") =>
  new Promise((resolve, reject) => {
    socket.on(on, () => {
      resolve(on);
      socket.destroy();
    });
    socket.on("error", reject);
  });

const kept = new https.Agent({ keepAlive: true, ca });
const plain = new http.Agent({ keepAlive: true });

const clients = {
  /** As payment libraries do: an agent of their own, and a list of whom to trust. */
  agent: (url) => body(https.get, url, { agent: kept }),
  "http-agent": (url) => body(http.get, url, { agent: plain }),
  "no-agent": (url) => body(url.startsWith("https") ? https.get : http.get, url, { agent: false }),
  "ca-list": (url) => body(importedGet, url, { ca: [ca] }),
  context: (url) => body(https.get, url, { agent: new https.Agent({ secureContext: tls.createSecureContext({ ca }) }) }),
  dispatcher: async (url) => (await request(url, { dispatcher: new Agent({ connect: { ca } }) })).body.text(),
  worker: (url) =>
    new Promise((resolve, reject) => {
      const code = `
        const { parentPort, workerData } = require("node:worker_threads");
        const { hostname, port } = new URL(workerData);
        const socket = require("node:net").connect(Number(port), hostname);
        socket.on("connect", () => parentPort.postMessage("connected"));
        socket.on("error", (e) => { throw e; });`;
      new Worker(code, { eval: true, workerData: url }).on("message", resolve).on("error", reject);
    }),
  socket: (url) => connected(net.connect({ host: new URL(url).hostname, port: Number(new URL(url).port) })),
  /** Written to before it is connected. */
  written: (url) => {
    const socket = new net.Socket().connect(Number(new URL(url).port), new URL(url).hostname);
    socket.write("EHLO shop\r\n");
    return connected(socket);
  },
  tls: (url) => connected(tls.connect(Number(new URL(url).port), new URL(url).hostname), "secureConnect"),
  http2: (url) => connected(http2.connect(url)),
  websocket: (url) => connected(new WebSocket(url), "open"),
};

http
  .createServer((req, res) => {
    const url = new URL(req.url, "http://fixture");
    clients[url.pathname.slice(1)](url.searchParams.get("url")).then(
      (text) => res.end(text),
      (e) => res.writeHead(502).end(`${e.code} ${e.message}`),
    );
  })
  .listen(Number(process.env.PORT ?? 0), "127.0.0.1", function () {
    console.log(`listening ${this.address().port}`);
  });
