// The shop's worker: it sends the mail the web server queues, and packs.

import { DelayedError, Worker } from "bullmq";
import { connection } from "./queue.mjs";

const mailer = new Worker(
  "mail",
  async (job, token) => {
    if (job.data.email?.startsWith("bounces")) throw new Error("the mailbox does not exist");
    // A mailbox that is full for now is tried again later, and that is no failure.
    if (job.data.email?.startsWith("full") && !job.data.later) {
      await job.updateData({ ...job.data, later: true });
      await job.moveToDelayed(Date.now() + 60_000, token);
      throw new DelayedError();
    }
    return { sent: job.data.email };
  },
  { connection },
);
const packer = new Worker("orders", async (job) => (job.name === "pack" ? Object.values(await job.getChildrenValues()) : job.data.part), {
  connection,
  concurrency: 2,
});
for (const worker of [mailer, packer]) worker.on("error", (error) => console.error(error));
console.log("listening 0");
