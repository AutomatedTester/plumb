import { test, after } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, writeFileSync } from "node:fs";
import { request } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { parseListen, startServer } from "../src/server.ts";
import { timelines } from "./helpers.ts";

const assets = mkdtempSync(join(tmpdir(), "liveview-assets-"));
writeFileSync(join(assets, "app.js"), "export {};\n");
const server = await startServer({ timelines, assets, host: "127.0.0.1", port: 0 });
after(() => server.close());

test("the page loads the app as a module and has a title", async () => {
  const res = await fetch(server.url);
  assert.equal(res.status, 200);
  assert.match(res.headers.get("content-type") ?? "", /text\/html/);
  const html = await res.text();
  assert.match(html, /<title>Plumb live view<\/title>/);
  assert.match(html, /<html lang="en">/);
  assert.match(html, /<script type="module" src="\.\/app\.js"><\/script>/);
});

test("scripts are served from the assets directory", async () => {
  const res = await fetch(new URL("app.js", server.url));
  assert.equal(res.status, 200);
  assert.match(res.headers.get("content-type") ?? "", /javascript/);
});

test("timelines are served read-only with the right types", async () => {
  const index = await fetch(new URL("timelines/index.json", server.url));
  assert.match(index.headers.get("content-type") ?? "", /application\/json/);
  const events = await fetch(new URL("timelines/checkout-pass/events.jsonl", server.url));
  assert.equal(events.status, 200);
  const blob = await fetch(
    new URL("timelines/blobs/07845ad4b0be020b36cee27719f49777b93b2328cf77a4c5c9b88e67df32229b", server.url),
  );
  assert.equal(blob.status, 200);
  const post = await fetch(new URL("timelines/index.json", server.url), { method: "POST" });
  assert.equal(post.status, 405);
});

test("blobs are sniffed for their media type and sandboxed", async () => {
  // The store keeps bytes only, so the server sniffs SVG, PNG and JPEG and
  // otherwise serves octets. A recorded SVG must never run script.
  const blob = await fetch(
    new URL("timelines/blobs/07845ad4b0be020b36cee27719f49777b93b2328cf77a4c5c9b88e67df32229b", server.url),
  );
  assert.match(blob.headers.get("content-type") ?? "", /image\/svg\+xml/);
  assert.match(blob.headers.get("content-security-policy") ?? "", /default-src 'none'.*sandbox/);
  assert.equal(blob.headers.get("x-content-type-options"), "nosniff");
  assert.match(blob.headers.get("cache-control") ?? "", /immutable/);
});

test("the page has a content security policy that allows only its own scripts", async () => {
  const res = await fetch(server.url);
  const csp = res.headers.get("content-security-policy") ?? "";
  assert.match(csp, /default-src 'self'/);
  assert.doesNotMatch(csp, /script-src[^;]*unsafe/);
});

/** GET with a chosen Host header, as a DNS-rebinding page would send. */
function statusWithHost(host: string): Promise<number> {
  const { hostname, port } = new URL(server.url);
  return new Promise((resolve, reject) => {
    const req = request({ host: hostname, port, path: "/timelines/index.json", headers: { host } }, (res) => {
      res.resume();
      resolve(res.statusCode ?? 0);
    });
    req.on("error", reject);
    req.end();
  });
}

test("requests for another host are refused, against DNS rebinding", async () => {
  const { port } = new URL(server.url);
  assert.equal(await statusWithHost(`evil.example:${port}`), 421);
  assert.equal(await statusWithHost(`localhost:${port}`), 200);
  assert.equal(await statusWithHost(`127.0.0.1:${port}`), 200);
});

test("--listen accepts host:port, a bare port and bracketed IPv6", () => {
  assert.deepEqual(parseListen("127.0.0.1:4600"), { host: "127.0.0.1", port: 4600 });
  assert.deepEqual(parseListen("4600"), { host: "127.0.0.1", port: 4600 });
  assert.deepEqual(parseListen("[::1]:0"), { host: "::1", port: 0 });
  assert.throws(() => parseListen("host:notaport"), /port/);
});

/** GET a path exactly as written: fetch() would normalise away the dots. */
function rawStatus(path: string): Promise<number> {
  const { hostname, port } = new URL(server.url);
  return new Promise((resolve, reject) => {
    const req = request({ host: hostname, port, path, method: "GET" }, (res) => {
      res.resume();
      resolve(res.statusCode ?? 0);
    });
    req.on("error", reject);
    req.end();
  });
}

test("nothing outside the two directories is served", async () => {
  for (const path of [
    "/timelines/../../package.json",
    "/timelines/%2e%2e/%2e%2e/package.json",
    "/timelines/checkout-pass%2f..%2f..%2fpackage.json",
    "/../package.json",
    "/missing.js",
    "/timelines/",
  ]) {
    assert.equal(await rawStatus(path), 404, path);
  }
});
