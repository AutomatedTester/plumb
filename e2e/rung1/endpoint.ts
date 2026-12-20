// Where rung 1 sends its WebDriver session: PLUMB_WEBDRIVER_URL, the HTTP
// WebDriver endpoint (such as Plumb's). WebdriverIO creates the session there
// and takes the BiDi WebSocket URL from the session's reply.

export interface WebDriverTarget {
  protocol: "http" | "https";
  hostname: string;
  port: number;
  path: string;
}

export function webdriverTarget(value: string): WebDriverTarget {
  let url: URL;
  try {
    url = new URL(value);
  } catch {
    throw new Error(`PLUMB_WEBDRIVER_URL=${value} is not a URL; expected http://host:port`);
  }
  if (url.protocol !== "http:" && url.protocol !== "https:") {
    throw new Error(
      `PLUMB_WEBDRIVER_URL=${value}: give the http(s) WebDriver endpoint; the BiDi WebSocket URL comes from the session`,
    );
  }
  const protocol = url.protocol === "https:" ? "https" : "http";
  return {
    protocol,
    hostname: url.hostname,
    port: url.port ? Number(url.port) : protocol === "https" ? 443 : 80,
    path: url.pathname,
  };
}
