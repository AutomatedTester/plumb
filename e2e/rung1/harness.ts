// Rung 1 of Plumb's adoption ladder, applied to Plumb itself: a stock
// WebdriverIO suite in BiDi mode, written the way an existing suite would be,
// with no Plumb code in it. Today it drives Chromium through chromedriver.
// Integration (W8) points it at Plumb's BiDi endpoint by setting
// PLUMB_BIDI_ENDPOINT, the only change rung 1 asks of a suite, and Plumb
// records each session as a timeline.
//
//   PLUMB_BIDI_ENDPOINT   http://host:port of a WebDriver endpoint (Plumb's in W8)
//   CHROME_BIN            the Chrome to drive locally (else WebdriverIO finds one)
//
// Without a probe there is no idle signal, so these runs rely on WebdriverIO's
// own waiting and are declared nondeterministic, as the architecture requires.
import { after, before } from "node:test";
import { join } from "node:path";
import { remote } from "webdriverio";
import { startServer, type RunningServer } from "../../liveview/src/server.ts";

const timelines = join(import.meta.dirname, "../../testdata/timelines");
const assets = join(import.meta.dirname, "../../liveview/dist");

export type Browser = Awaited<ReturnType<typeof remote>>;

function options(): Parameters<typeof remote>[0] {
  const chromeOptions: Record<string, unknown> = { args: ["--headless=new", "--no-sandbox", "--window-size=1200,900"] };
  if (process.env["CHROME_BIN"]) chromeOptions["binary"] = process.env["CHROME_BIN"];
  const base = {
    logLevel: "warn" as const,
    capabilities: { browserName: "chrome", webSocketUrl: true, "goog:chromeOptions": chromeOptions },
  };
  const endpoint = process.env["PLUMB_BIDI_ENDPOINT"];
  if (!endpoint) return base;
  const url = new URL(endpoint);
  return {
    ...base,
    protocol: url.protocol.replace(":", ""),
    hostname: url.hostname,
    port: Number(url.port),
    path: url.pathname,
  };
}

/** Starts the live view and one browser session for the file. */
export function rung1Suite(): { browser: () => Browser; url: (hash?: string) => string } {
  let browser: Browser | undefined;
  let server: RunningServer | undefined;
  before(async () => {
    server = await startServer({ timelines, assets, host: "127.0.0.1", port: 0 });
    browser = await remote(options());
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
