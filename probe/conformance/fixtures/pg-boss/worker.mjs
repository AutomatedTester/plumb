// The shop's worker: it sends the mail the web server queues.

import { openQueue, pool } from "./queue.mjs";

const boss = await openQueue();

await boss.work("receipt", async ([job]) => {
  if (job.data.email.startsWith("bounces")) throw new Error("the mailbox does not exist");
  await pool.query("UPDATE orders SET receipt_sent = true WHERE id = $1", [job.data.order]);
});
await boss.work("undelivered", async ([job]) => {
  await pool.query("INSERT INTO undelivered (email) VALUES ($1)", [job.data.email]);
});
await boss.work("reminder", async () => {
  throw new Error("the mail server is down");
});
console.log("listening 0");
