// A slow connection to a shop, for scripts only. A shop that is rendered on
// its server shows its page at once, and its buttons do what they should only
// after its scripts have come: this makes that time long enough to matter.
//
// It is a service of its own in front of the shop (spul.toml), which knows
// nothing of it. It has no probe, so the time it takes is real time.
import { createServer, request, type IncomingMessage, type ServerResponse } from "node:http";

/** How long each script is held. A page's requests are answered one after
 * another, so a page with ten scripts waits ten times this. */
const HOLD_MS = 250;

const READY = "/slow-scripts/ready";

/** The address of the shop, the one other service in the slice. */
function shopUrl(): URL {
  const shops = Object.entries(process.env).filter(([name]) => /^SPUL_SERVICE_SHOP_\w+_URL$/.test(name));
  const [shop] = shops;
  if (!shop?.[1] || shops.length > 1) {
    throw new Error(`expected one shop to stand in front of, found ${shops.map(([name]) => name).join(", ") || "none"}`);
  }
  return new URL(shop[1]);
}

const shop = shopUrl();

function pass(asked: IncomingMessage, answer: ServerResponse): void {
  const { method, headers } = asked;
  const onward = request(new URL(asked.url ?? "/", shop), { method, headers: { ...headers, host: shop.host } }, (got) => {
    const give = () => {
      answer.writeHead(got.statusCode ?? 502, got.headers);
      got.pipe(answer);
    };
    if (/javascript/.test(got.headers["content-type"] ?? "")) setTimeout(give, HOLD_MS);
    else give();
  });
  onward.on("error", () => answer.destroy());
  asked.pipe(onward);
}

createServer((asked, answer) => {
  if (asked.url === READY) answer.end("ready");
  else pass(asked, answer);
}).listen(Number(process.env["PORT"]), "127.0.0.1");
