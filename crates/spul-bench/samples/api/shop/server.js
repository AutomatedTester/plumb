import { createServer } from "node:http";

const EDITION = 0;

createServer((request, response) => {
  const quantity = Number(new URL(request.url, "http://shop").searchParams.get("quantity"));
  response.setHeader("content-type", "application/json");
  response.end(JSON.stringify({ edition: EDITION, cents: quantity * 1440 }));
}).listen(Number(process.env.PORT ?? 4310), "127.0.0.1");
