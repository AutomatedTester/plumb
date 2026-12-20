// Rung 1 runs on the browser PLUMB_BROWSER names, as the rest of Plumb's
// tests do: Chrome by default, or Firefox.
import { test } from "node:test";
import assert from "node:assert/strict";
import { capabilities } from "../rung1/capabilities.ts";

// WebdriverIO reads CHROMEDRIVER_PATH itself.
test("Chrome is the default, headless, with CHROME_BIN", () => {
  assert.deepEqual(capabilities({ CHROME_BIN: "/c/chrome" }, false), {
    browserName: "chrome",
    webSocketUrl: true,
    "goog:chromeOptions": { args: ["--headless=new", "--no-sandbox", "--window-size=1200,900"], binary: "/c/chrome" },
  });
});

test("PLUMB_BROWSER=firefox drives Firefox, headless, with PLUMB_FIREFOX and PLUMB_GECKODRIVER", () => {
  const env = { PLUMB_BROWSER: "firefox", PLUMB_FIREFOX: "/f/firefox", PLUMB_GECKODRIVER: "/f/geckodriver" };
  assert.deepEqual(capabilities(env, false), {
    browserName: "firefox",
    webSocketUrl: true,
    "moz:firefoxOptions": { args: ["-headless", "--width=1200", "--height=900"], binary: "/f/firefox" },
    "wdio:geckodriverOptions": { binary: "/f/geckodriver" },
  });
});

test("without paths, WebdriverIO finds the browser and its driver", () => {
  assert.deepEqual(capabilities({ PLUMB_BROWSER: "firefox" }, false), {
    browserName: "firefox",
    webSocketUrl: true,
    "moz:firefoxOptions": { args: ["-headless", "--width=1200", "--height=900"] },
  });
});

test("a remote endpoint starts its own driver, so none is named", () => {
  const caps = capabilities({ PLUMB_BROWSER: "firefox", PLUMB_GECKODRIVER: "/f/geckodriver" }, true);
  assert.equal(caps["wdio:geckodriverOptions"], undefined);
});

test("an unknown browser fails loudly", () => {
  assert.throws(() => capabilities({ PLUMB_BROWSER: "safari" }, false), /PLUMB_BROWSER=safari/);
});
