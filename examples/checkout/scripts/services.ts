// Starts the checkout's services as Plumb would (spec/services.md): each in
// its own directory, with PORT and DATABASE_URL set, and the URL of every
// other service it calls. PORT=0 picks a free port; each service prints
// "<name> listening on <url>" once it accepts connections.
import { spawn, type ChildProcess } from "node:child_process";
import { createInterface } from "node:readline";
import { join } from "node:path";
import { PRICING, PYCACHE, VENV_PYTHON } from "./python.ts";

export interface Running {
  name: string;
  url: string;
  child: ChildProcess;
  stop(): Promise<void>;
}

/** Spawns a service and resolves with its URL once it is listening. */
export async function startService(
  name: string,
  program: string,
  args: string[],
  cwd: string,
  env: Record<string, string>,
): Promise<Running> {
  const child = spawn(program, args, { cwd, env: { ...process.env, PORT: "0", ...env }, stdio: ["ignore", "pipe", "inherit"] });
  const exited = new Promise<number | null>((resolve) => child.once("exit", (code) => resolve(code)));
  const stop = async () => {
    if (child.exitCode === null && child.signalCode === null) child.kill();
    await exited;
  };
  const failed = new Promise<never>((_, reject) => {
    child.once("error", (e) => reject(new Error(`cannot start ${name}: ${e.message}`)));
    void exited.then((code) => reject(new Error(`${name} exited with ${code} before listening`)));
  });
  const listening = (async () => {
    const lines = createInterface({ input: child.stdout! });
    for await (const line of lines) {
      const prefix = `${name} listening on `;
      if (line.startsWith(prefix)) {
        lines.close();
        child.stdout!.resume();
        return line.slice(prefix.length).trim();
      }
      process.stdout.write(`${line}\n`);
    }
    throw new Error(`${name} closed its output before listening`);
  })();
  const url = await Promise.race([listening, failed]);
  return { name, url, child, stop };
}

/** The Python pricing service, on its own database. */
export function startPricing(databaseUrl: string): Promise<Running> {
  return startService("pricing", VENV_PYTHON, ["-m", "pricing"], PRICING, { DATABASE_URL: databaseUrl, PYTHONPYCACHEPREFIX: PYCACHE });
}

export const CHECKOUT = join(import.meta.dirname, "..");

export const CART = join(CHECKOUT, "cart");

/** The Node.js cart service, on its own database, calling pricing and,
 * when given, a mail provider, with `extra` added to its environment. */
export function startCart(databaseUrl: string, pricingUrl: string, mailUrl?: string, extra: Record<string, string> = {}): Promise<Running> {
  const env: Record<string, string> = { ...extra, DATABASE_URL: databaseUrl, PLUMB_SERVICE_PRICING_URL: pricingUrl };
  if (mailUrl !== undefined) env["MAIL_URL"] = mailUrl;
  return startService("cart", process.execPath, ["src/server.ts"], CART, env);
}
