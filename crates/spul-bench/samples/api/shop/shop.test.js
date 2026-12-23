// Asks the service through Spul with no client library, so that the sample
// needs nothing installed.
import { test } from "node:test";
import assert from "node:assert/strict";

test("two mugs cost twice one", async (t) => {
  const socket = new WebSocket(process.env.SPUL_URL);
  await new Promise((open, fail) => Object.assign(socket, { onopen: open, onerror: fail }));
  let id = 0;
  const call = (method, params) =>
    new Promise((answered, failed) => {
      socket.onmessage = ({ data }) => {
        const { result, error } = JSON.parse(data);
        error ? failed(new Error(error.message)) : answered(result);
      };
      socket.send(JSON.stringify({ jsonrpc: "2.0", id: ++id, method, params }));
    });
  // An error leaves the socket open, which would keep the test running.
  t.after(() => socket.close());
  const { session } = await call("session.new", { client: "none", test: "@sample/shop::two mugs cost twice one" });
  const reply = await call("http.send", { session, service: "shop", method: "GET", path: "/price?quantity=2" });
  await call("session.end", { session });
  assert.equal(reply.body.cents, 2880);
});
