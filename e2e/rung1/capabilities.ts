// The browser rung 1 drives: the one SPUL_BROWSER names, as for the rest of
// Spul's browser tests.
//
//   SPUL_BROWSER       chrome (the default) or firefox
//   CHROME_BIN          the Chrome to drive (else WebdriverIO finds one);
//                       WebdriverIO reads CHROMEDRIVER_PATH for its driver
//   SPUL_FIREFOX       the Firefox to drive (else WebdriverIO finds one)
//   SPUL_GECKODRIVER   the geckodriver to start (else one is downloaded)
//
// Through a remote endpoint (SPUL_WEBDRIVER_URL) the endpoint starts the
// driver, so none is named.

type Env = Record<string, string | undefined>;

export function capabilities(env: Env, remote: boolean): WebdriverIO.Capabilities {
  const browser = env["SPUL_BROWSER"] ?? "chrome";
  if (browser === "chrome") {
    const chrome = env["CHROME_BIN"];
    return {
      browserName: "chrome",
      webSocketUrl: true,
      "goog:chromeOptions": {
        args: ["--headless=new", "--no-sandbox", "--window-size=1200,900"],
        ...(chrome ? { binary: chrome } : {}),
      },
    };
  }
  if (browser === "firefox") {
    const firefox = env["SPUL_FIREFOX"];
    const geckodriver = env["SPUL_GECKODRIVER"];
    return {
      browserName: "firefox",
      webSocketUrl: true,
      "moz:firefoxOptions": {
        // Firefox ignores --window-size; these give the same 1200x900 window.
        args: ["-headless", "--width=1200", "--height=900"],
        ...(firefox ? { binary: firefox } : {}),
      },
      ...(!remote && geckodriver ? { "wdio:geckodriverOptions": { binary: geckodriver } } : {}),
    };
  }
  throw new Error(`SPUL_BROWSER=${browser}: rung 1 drives chrome or firefox`);
}
