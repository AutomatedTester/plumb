// Rung 1 runs on the browser SPUL_BROWSER names, as the rest of Spul's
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

test("SPUL_BROWSER=firefox drives Firefox, headless, with SPUL_FIREFOX and SPUL_GECKODRIVER", () => {
  const env = { SPUL_BROWSER: "firefox", SPUL_FIREFOX: "/f/firefox", SPUL_GECKODRIVER: "/f/geckodriver" };
  assert.deepEqual(capabilities(env, false), {
    browserName: "firefox",
    webSocketUrl: true,
    "moz:firefoxOptions": { args: ["-headless", "--width=1200", "--height=900"], binary: "/f/firefox" },
    "wdio:geckodriverOptions": { binary: "/f/geckodriver" },
  });
});

test("without paths, WebdriverIO finds the browser and its driver", () => {
  assert.deepEqual(capabilities({ SPUL_BROWSER: "firefox" }, false), {
    browserName: "firefox",
    webSocketUrl: true,
    "moz:firefoxOptions": { args: ["-headless", "--width=1200", "--height=900"] },
  });
});

test("a remote endpoint starts its own driver, so none is named", () => {
  const caps = capabilities({ SPUL_BROWSER: "firefox", SPUL_GECKODRIVER: "/f/geckodriver" }, true);
  assert.equal("wdio:geckodriverOptions" in caps, false);
});

test("an unknown browser fails loudly", () => {
  assert.throws(() => capabilities({ SPUL_BROWSER: "safari" }, false), /SPUL_BROWSER=safari/);
});
