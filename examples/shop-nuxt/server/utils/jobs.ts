import { sql } from 'drizzle-orm'
import { fromDrizzle, PgBoss } from 'pg-boss'
import { type Email, sendReceipt } from '../services/receipts'
import type { Db } from '../services/types'

const RECEIPT = 'order-receipt'

interface ReceiptJob {
  order: number
}

async function sendEmail(email: Email) {
  const { mailUrl } = useRuntimeConfig()
  if (mailUrl) await $fetch(mailUrl, { method: 'POST', body: email, retry: 0 })
  else console.info(`No mail provider, so not sent: “${email.subject}” to ${email.to}`)
}

async function start() {
  const boss = new PgBoss({ connectionString: process.env.DATABASE_URL, useListenNotify: true })
  boss.on('error', error => console.error('The job queue:', error))
  await boss.start()
  await boss.createQueue(RECEIPT, { retryLimit: 5, retryDelay: 10 * 60, notify: true })
  await boss.work<ReceiptJob>(RECEIPT, async (jobs) => {
    for (const job of jobs) await sendReceipt(useDb(), job.data.order, sendEmail, () => new Date())
  })
  return boss
}

let boss: ReturnType<typeof start> | undefined

/** The job queue, and the worker beside it, started once in each server. */
export const useJobs = () => (boss ??= start())

/** Queues an order's receipt as part of the transaction that places it. */
export async function queueReceipt(tx: Db, order: number) {
  const jobs = await useJobs()
  await jobs.send(RECEIPT, { order } satisfies ReceiptJob, { db: fromDrizzle(tx, sql) })
}

export async function stopJobs() {
  await (await boss)?.stop()
}
