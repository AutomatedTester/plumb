// Rung 1 of Plumb's adoption ladder, applied to Plumb itself: a stock
// WebdriverIO suite in BiDi mode, written the way an existing suite would be,
// with no Plumb code in it. Today it drives Chromium through chromedriver.
// Integration (W8) points it at Plumb by setting PLUMB_WEBDRIVER_URL, the
// only change rung 1 asks of a suite, and Plumb records each session as a
// timeline.
//
//   PLUMB_WEBDRIVER_URL   http(s)://host:port of a WebDriver endpoint (Plumb's in
//                         W8); the BiDi WebSocket URL comes from its session reply
//   CHROME_BIN            the Chrome to drive locally (else WebdriverIO finds one)
//   CHROMEDRIVER_PATH     the chromedriver to use locally (else one is downloaded)
//
// Without a probe there is no idle signal, so these runs rely on WebdriverIO's
// own waiting and are declared nondeterministic, as the architecture requires.
import { after, before } from "node:test";
import { join } from "node:path";
import { remote } from "webdriverio";
import { startServer, type RunningServer } from "../../liveview/src/server.ts";
import { webdriverTarget, type WebDriverTarget } from "./endpoint.ts";

const timelines = join(import.meta.dirname, "../../testdata/timelines");
const assets = join(import.meta.dirname, "../../liveview/dist");

export type Browser = Awaited<ReturnType<typeof remote>>;

function options(target: WebDriverTarget | undefined): Parameters<typeof remote>[0] {
  const chromeOptions: Record<string, unknown> = { args: ["--headless=new", "--no-sandbox", "--window-size=1200,900"] };
  if (process.env["CHROME_BIN"]) chromeOptions["binary"] = process.env["CHROME_BIN"];
  const base = {
    logLevel: "warn" as const,
    capabilities: { browserName: "chrome", webSocketUrl: true, "goog:chromeOptions": chromeOptions },
  };
  return target ? { ...base, ...target } : base;
}

/** Starts the live view and one browser session for the file. */
export function rung1Suite(): { browser: () => Browser; url: (hash?: string) => string } {
  let browser: Browser | undefined;
  let server: RunningServer | undefined;
  before(async () => {
    const given = process.env["PLUMB_WEBDRIVER_URL"];
    const target = given ? webdriverTarget(given) : undefined;
    server = await startServer({ timelines, assets, host: "127.0.0.1", port: 0 });
    // If this throws part way, WebdriverIO may already have started a local
    // driver; the rung1 script's --test-force-exit and --test-timeout make
    // sure that never hangs the run.
    browser = await remote(options(target));
    if (target && (browser.options.hostname !== target.hostname || browser.options.port !== target.port)) {
      throw new Error(`asked for ${given} but WebdriverIO connected to ${browser.options.hostname}:${browser.options.port}`);
    }
  });
  after(async () => {
    try {
      await browser?.deleteSession();
    } finally {
      await server?.close();
    }
  });
  let loads = 0;
  return {
    browser: () => browser!,
    // A fresh query string makes each test load the page anew, rather than
    // only change the hash of the page the last test left behind.
    url: (hash = "") => `${server!.url}?load=${++loads}${hash}`,
  };
}
