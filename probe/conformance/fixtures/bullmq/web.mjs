// The shop's web server: it takes orders, and leaves the mail to the worker.

import { createServer } from "node:http";
import { Worker } from "bullmq";
import { connection, exports_, flows, mail, orders } from "./queue.mjs";

/** Takes exports off their queue by hand, a request at a time. */
const exporter = new Worker("exports", null, { connection });
const id = (job) => ({ job: job?.id });

const routes = {
  "POST /orders": async ({ email }) => id(await mail.add("receipt", { email })),
  "POST /newsletters": async ({ emails }) => ({
    jobs: (await mail.addBulk(emails.map((email) => ({ name: "newsletter", data: { email } })))).map((job) => job.id),
  }),
  // One for each customer, however often it is asked for.
  "POST /reminders": async ({ email, hours }) =>
    id(await mail.add("reminder", { email }, { jobId: `reminder-${email}`, delay: hours * 3_600_000 })),
  "POST /reminders/move": async ({ job, hours }) => (await mail.getJob(job)).changeDelay(hours * 3_600_000),
  "POST /reminders/now": async ({ job }) => (await mail.getJob(job)).promote(),
  "POST /reminders/cancel": async ({ job }) => mail.remove(job),
  "POST /drain": async () => mail.drain(true),
  // The latest price wins.
  "POST /prices": async ({ price }) =>
    id(await mail.add("price", { price }, { delay: 60_000, deduplication: { id: "price", ttl: 60_000, extend: true, replace: true } })),
  "POST /failures": async ({ email, delay }) => id(await mail.add("receipt", { email }, { backoff: { type: "fixed", delay } })),
  "POST /failures/retry": async ({ job }) => (await mail.getJob(job)).retry(),
  // An order is packed once each of its parts is picked.
  "POST /packages": async ({ parts }) => {
    const { job, children } = await flows.add({
      name: "pack",
      queueName: "orders",
      children: parts.map((part) => ({ name: "pick", queueName: "orders", data: { part } })),
    });
    return { job: job.id, children: children.map((it) => it.job.id) };
  },
  "POST /exports": async () => id(await exports_.add("export", {})),
  "POST /exports/run": async () => {
    const job = await exporter.getNextJob("web");
    await job.moveToCompleted("done", "web", false);
    return id(job);
  },
  "POST /digest": async () => id(await orders.upsertJobScheduler("digest", { every: 3_600_000 }, { name: "digest" })),
};

const server = createServer(async (req, res) => {
  let body = "";
  for await (const chunk of req) body += chunk;
  res.setHeader("content-type", "application/json");
  try {
    const answer = await routes[`${req.method} ${req.url}`](JSON.parse(body));
    res.end(JSON.stringify(answer ?? null));
  } catch (error) {
    console.error(error);
    res.statusCode = 500;
    res.end(JSON.stringify({ error: error.message }));
  }
});
server.listen(Number(process.env.PORT), "127.0.0.1", () => console.log(`listening ${server.address().port}`));
