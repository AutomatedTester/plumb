// Rung 1 asks one change of an existing suite: its remote address. Getting
// that address wrong must fail loudly, never fall back to a local browser.
import { test } from "node:test";
import assert from "node:assert/strict";
import { webdriverTarget } from "../rung1/endpoint.ts";

test("an explicit port and path are kept", () => {
  assert.deepEqual(webdriverTarget("http://127.0.0.1:4444/wd/hub"), {
    protocol: "http",
    hostname: "127.0.0.1",
    port: 4444,
    path: "/wd/hub",
  });
});

test("a URL without a port uses its scheme's default, never port 0", () => {
  assert.equal(webdriverTarget("http://plumb/").port, 80);
  assert.equal(webdriverTarget("http://plumb:80/").port, 80);
  assert.equal(webdriverTarget("https://plumb/").port, 443);
});

test("a BiDi WebSocket URL is refused with a pointer to the HTTP endpoint", () => {
  assert.throws(() => webdriverTarget("ws://127.0.0.1:9222/session"), /http.*WebDriver endpoint/);
});

test("something that is not a URL is refused", () => {
  assert.throws(() => webdriverTarget("127.0.0.1:4444"), /PLUMB_WEBDRIVER_URL/);
});
