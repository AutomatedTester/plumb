// A shop that keeps its carts, its cache and its list of parcels in Redis. It
// knows nothing of Spul.

import { createServer } from "node:http";
import { Queue } from "bullmq";
import { Redis } from "ioredis";

const redis = new Redis(process.env.REDIS_URL);
/** What is asked together in one go is sent together. */
const batched = new Redis(process.env.REDIS_URL, { enableAutoPipelining: true });
/** Its keys are the search's own. */
const search = new Redis(process.env.REDIS_URL, { keyPrefix: "search:" });
/** The queue shares the shop's connection. */
const mail = new Queue("mail", { connection: redis });

/** Lets a visitor in, unless there were too many of late. */
redis.defineCommand("admit", {
  numberOfKeys: 1,
  lua: `local n = redis.call("INCR", KEYS[1])
        if n == 1 then redis.call("PEXPIRE", KEYS[1], ARGV[1]) end
        return n <= tonumber(ARGV[2]) and 1 or 0`,
});

const consumer = redis.duplicate();
const parcels = [];

const routes = {
  "POST /carts": async ({ cart, items }) => {
    await redis.hset(`cart:${cart}`, items);
    return redis.hgetall(`cart:${cart}`);
  },
  "POST /products": async ({ product }) => {
    const cached = await redis.get(`product:${product}`);
    if (cached) return JSON.parse(cached);
    const found = { product, price: 7 };
    await redis.set(`product:${product}`, JSON.stringify(found), "EX", 60);
    return found;
  },
  "POST /admit": async ({ visitor }) => redis.admit(`visits:${visitor}`, 60_000, 2),
  "POST /pipeline": async () => (await redis.pipeline().incr("views").get("missing").lpush("views", "x").exec()).map(([error, value]) => error?.message ?? value),
  "POST /checkout": async ({ cart }) => {
    await redis.watch(`cart:${cart}`);
    const [, [, left]] = await redis.multi().rpush("orders", cart).del(`cart:${cart}`).exec();
    return left;
  },
  // Someone else changed the cart in between.
  "POST /checkout/late": async ({ cart }) => {
    await redis.watch(`cart:${cart}`);
    await search.call("SET", "x", "1");
    await batched.hset(`cart:${cart}`, "late", 1);
    return redis.multi().rpush("orders", cart).exec();
  },
  "POST /batched": async () => Promise.all([batched.get("a"), batched.get("b")]),
  "POST /search": async ({ words }) => search.mget(words),
  "POST /wrong": async () => redis.set("name", "ada").then(() => redis.incr("name")).catch((error) => error.message),
  "POST /buffers": async () => (await redis.lrangeBuffer(Buffer.from("orders"), 0, -1)).map(String),
  "POST /groups": async () => redis.xgroup("CREATE", "stream", "readers", "$", "MKSTREAM"),
  "POST /mail": async () => (await mail.add("receipt", {})).id,
  // Waits for the next parcel, for so many seconds at most.
  "POST /parcels/next": async ({ seconds }) => (await consumer.blpop("parcels", seconds))?.[1] ?? null,
  "POST /parcels/stream": async ({ ms }) => (await consumer.xread("COUNT", 1, "BLOCK", ms, "STREAMS", "scans", "$"))?.[0][0] ?? null,
  "POST /parcels/wait": async ({ seconds }) => {
    consumer.blpop("parcels", seconds).then((parcel) => parcels.push(parcel?.[1] ?? "none"));
  },
  "POST /parcels/seen": async () => parcels,
  "POST /parcels": async ({ parcel }) => redis.rpush("parcels", parcel),
  "POST /subscribe": async () => {
    const news = redis.duplicate();
    await news.subscribe("news");
  },
};

const server = createServer(async (req, res) => {
  let body = "";
  for await (const chunk of req) body += chunk;
  res.setHeader("content-type", "application/json");
  try {
    res.end(JSON.stringify((await routes[`${req.method} ${req.url}`](JSON.parse(body))) ?? null));
  } catch (error) {
    console.error(error);
    res.statusCode = 500;
    res.end(JSON.stringify({ error: error.message }));
  }
});
server.listen(Number(process.env.PORT), "127.0.0.1", () => console.log(`listening ${server.address().port}`));
