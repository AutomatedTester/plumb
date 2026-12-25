// Starts Chrome as Spul does, again and again; when a session is not created, prints what chromedriver logged.
import { spawn, spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, existsSync, readdirSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir, availableParallelism } from "node:os";
import { join } from "node:path";
const [secs, ...levels] = process.argv.slice(2);
const driver = process.env.SPUL_CHROMEDRIVER, chrome = process.env.SPUL_CHROME, win = process.platform === "win32";
console.log("cores", availableParallelism());
const freePort = () => new Promise((ok) => { const s = createServer().listen(0, "127.0.0.1", () => { const p = s.address().port; s.close(() => ok(p)); }); });
async function once() {
  const dir = mkdtempSync(join(tmpdir(), "try-cr-")), port = await freePort(), log = join(dir, "driver.log");
  const d = spawn(driver, [`--port=${port}`, "--log-level=ALL", `--log-path=${log}`], { env: { ...process.env, TMP: dir, TEMP: dir, TMPDIR: dir }, stdio: ["ignore", "pipe", "ignore"] });
  const exited = new Promise((ok) => d.on("exit", ok));
  await new Promise((ok, no) => { let s = ""; d.stdout.on("data", (c) => { s += c; if (/started successfully/.test(s)) ok(); }); d.on("exit", () => no(new Error("driver exited " + s))); });
  const ws = new WebSocket(`ws://127.0.0.1:${port}/session`);
  let id = 0; const waiting = new Map();
  await new Promise((ok, no) => { ws.onopen = ok; ws.onerror = () => no(new Error("no websocket")); });
  ws.onmessage = (m) => { const a = JSON.parse(m.data); waiting.get(a.id)?.(a); };
  const ask = (method, params) => new Promise((ok) => { const i = ++id; const t = setTimeout(() => ok({ error: "no answer in 60 s" }), 60000); waiting.set(i, (a) => { clearTimeout(t); ok(a); }); ws.send(JSON.stringify({ id: i, method, params })); });
  const t = Date.now();
  const a = await ask("session.new", { capabilities: { alwaysMatch: { "goog:chromeOptions": { binary: chrome, args: [...ARGS, `--user-data-dir=${join(dir, "profile")}`, "--enable-logging", "--v=0", `--log-file=${join(dir, "chrome.log")}`] } } } });
  const took = Date.now() - t, bad = a.type === "error" || a.error;
  if (bad) {
    console.log(`BAD after ${took} ms: ${JSON.stringify(a).slice(0, 300)}`);
    if (shown++ < 6) {
      console.log("--- driver log"); console.log(readFileSync(log, "utf8").split("\n").map((l) => l.slice(0, 260)).slice(-90).join("\n"));
      const c = join(dir, "chrome.log"); console.log("--- chrome log"); console.log(existsSync(c) ? readFileSync(c, "utf8").split("\n").map((l) => l.slice(0, 260)).slice(-40).join("\n") : "(none)");
      const p = join(dir, "profile"); console.log("--- profile", existsSync(p) ? readdirSync(p).join(" ") : "(none)"); const ap = join(p, "DevToolsActivePort"); if (existsSync(ap)) console.log(readFileSync(ap, "utf8"));
      if (win) console.log(spawnSync("netstat", ["-ano", "-p", "TCP"], { encoding: "utf8" }).stdout.split("\n").length, "netstat lines");
    }
  } else await ask("browser.close", {});
  ws.close();
  if (win) spawnSync("taskkill", ["/T", "/F", "/PID", String(d.pid)]); else d.kill();
  await exited;
  const pid = a.result?.capabilities?.["goog:processID"]; if (!win && pid) try { process.kill(pid); } catch {}
  await new Promise((ok) => setTimeout(ok, 300));
  try { rmSync(dir, { recursive: true, force: true }); } catch {}
  return !bad;
}
const ARGS = JSON.parse(process.env.CR_ARGS); let shown = 0;
for (const level of levels.map(Number)) {
  const until = Date.now() + secs * 1000; let n = 0, bad = 0, other = 0;
  await Promise.all(Array.from({ length: level }, async () => { while (Date.now() < until) { try { if (!(await once())) bad++; n++; } catch (e) { other++; console.log("OTHER", e.message.slice(0, 300)); } } }));
  console.log(`CHROME ${level} at once: ${n} sessions, ${bad} not created, ${other} other`);
}
process.exit(0);
