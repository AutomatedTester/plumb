// The browser rung 1 drives: the one PLUMB_BROWSER names, as for the rest of
// Plumb's browser tests.
//
//   PLUMB_BROWSER       chrome (the default) or firefox
//   CHROME_BIN          the Chrome to drive (else WebdriverIO finds one);
//                       WebdriverIO reads CHROMEDRIVER_PATH for its driver
//   PLUMB_FIREFOX       the Firefox to drive (else WebdriverIO finds one)
//   PLUMB_GECKODRIVER   the geckodriver to start (else one is downloaded)
//
// Through a remote endpoint (PLUMB_WEBDRIVER_URL) the endpoint starts the
// driver, so none is named.

type Env = Record<string, string | undefined>;

export type Capabilities = Record<string, unknown>;

export function capabilities(env: Env, remote: boolean): Capabilities {
  const browser = env["PLUMB_BROWSER"] ?? "chrome";
  if (browser === "chrome") {
    const options: Record<string, unknown> = { args: ["--headless=new", "--no-sandbox", "--window-size=1200,900"] };
    if (env["CHROME_BIN"]) options["binary"] = env["CHROME_BIN"];
    return { browserName: "chrome", webSocketUrl: true, "goog:chromeOptions": options };
  }
  if (browser === "firefox") {
    const options: Record<string, unknown> = { args: ["-headless", "--width=1200", "--height=900"] };
    if (env["PLUMB_FIREFOX"]) options["binary"] = env["PLUMB_FIREFOX"];
    const caps: Capabilities = { browserName: "firefox", webSocketUrl: true, "moz:firefoxOptions": options };
    if (!remote && env["PLUMB_GECKODRIVER"]) caps["wdio:geckodriverOptions"] = { binary: env["PLUMB_GECKODRIVER"] };
    return caps;
  }
  throw new Error(`PLUMB_BROWSER=${browser}: rung 1 drives chrome or firefox`);
}
