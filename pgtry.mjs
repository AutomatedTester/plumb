// Starts and stops servers under load; when the directory stays held, says by whom and how long.
import { spawnSync, spawn } from "node:child_process";
import { rmSync, mkdtempSync, readFileSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
const bin = process.env.SPUL_POSTGRES_BIN, end = Date.now() + Number(process.argv[2]) * 1000;
let hogs = [];
const makeHogs = (n) => hogs = Array.from({ length: n }, () => spawn(process.execPath, ["-e", "require('os').setPriority(-14);for(;;);"]));
const port = () => new Promise((ok) => { const s = createServer().listen(0, "127.0.0.1", () => { const p = s.address().port; s.close(() => ok(p)); }); });
const must = (p, a, o = {}) => { const r = spawnSync(join(bin, p), a, { encoding: "utf8", ...o }); if (r.status !== 0) throw new Error(`${p} ${r.status} ${r.stderr}`); };
const alive = (pid) => { try { process.kill(pid, 0); return true; } catch { return false; } };
const procs = () => spawnSync("powershell", ["-NoProfile", "-Command", "Get-CimInstance Win32_Process | Where-Object { $_.Name -match 'postgres|pg_ctl|cmd.exe|psql' } | ForEach-Object { \"$($_.ProcessId) parent $($_.ParentProcessId) $($_.Name) $($_.CommandLine)\" }"], { encoding: "utf8" }).stdout;

import { promisify } from "node:util"; import { execFile } from "node:child_process";
const exec = promisify(execFile);
const ctl = async (p, a, stdio) => new Promise((ok) => { const c = spawn(join(bin, p), a, { stdio: stdio ?? ["ignore", "pipe", "pipe"] }); let out = ""; c.stdout?.on("data", (d) => out += d); c.stderr?.on("data", (d) => out += d); c.on("close", (code) => ok({ code, out: out.trim() })); });
async function server() {
  const dir = mkdtempSync(join(tmpdir(), "try-pg-")), data = join(dir, "data"), p = await port();
  let r = await ctl("initdb", ["--pgdata", data, "--username", "postgres", "--auth", "trust", "--no-sync", "--encoding", "UTF8", "--locale", "C"]);
  if (r.code) throw new Error("initdb " + r.out);
  r = await ctl("pg_ctl", ["--pgdata", data, "--log", join(dir, "log"), "--options", `-p ${p} -c listen_addresses=127.0.0.1 -c fsync=off`, "--wait", "start"], "ignore");
  if (r.code) { console.log("START FAILED", r.code); return; }
  return { dir, data, p, pid: Number(readFileSync(join(data, "postmaster.pid"), "utf8").split("\n")[0]) };
}
const removal = (dir) => { try { rmSync(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 }); return "deleted"; } catch (e) { return e.message; } };
// 1. What deleting the directory of a server that still runs says.
{ const s = await server(); console.log("DEMO running server:", removal(s.dir), "| alive", alive(s.pid)); console.log(spawnSync("taskkill", ["/T", "/F", "/PID", String(s.pid)], { encoding: "utf8" }).stdout.trim()); console.log("DEMO after taskkill:", removal(s.dir)); }
// 2. pg_ctl stop with no pid file.
{ const s = await server(); rmSync(join(s.data, "postmaster.pid")); const r = await ctl("pg_ctl", ["--pgdata", s.data, "--mode", "immediate", "--wait", "stop"]); console.log("DEMO no pid file:", r.code, r.out, "|", removal(s.dir), "| alive", alive(s.pid)); spawnSync("taskkill", ["/T", "/F", "/PID", String(s.pid)]); console.log("then", removal(s.dir)); }
// 3. Five servers at once with clients, on a starved machine.
for (const level of [0, 4, 8]) {
  makeHogs(level); const until = Date.now() + 200000; let n = 0, bad = 0;
  await Promise.all(Array.from({ length: 5 }, async () => {
    while (Date.now() < until) {
      const s = await server(); if (!s) continue;
      const clients = [1, 2, 3].map(() => spawn(join(bin, "psql"), ["--no-psqlrc", "--dbname", `postgres://postgres@127.0.0.1:${s.p}/postgres`, "--command", "select pg_sleep(60)"], { stdio: "ignore" }));
      await new Promise((ok) => setTimeout(ok, 700)); clients.forEach((c) => c.kill());
      const t = Date.now(), r = await ctl("pg_ctl", ["--pgdata", s.data, "--mode", "immediate", "--wait", "stop"]), stop = Date.now() - t; n++;
      const was = alive(s.pid), said = removal(s.dir), all = Date.now() - t - stop;
      if (r.code || said !== "deleted" || was || all > 1500) { bad++; if (bad < 12) console.log(`BAD level ${level}: stop ${r.code} in ${stop} ms "${r.out}" | alive ${was} now ${alive(s.pid)} | ${said} in ${all} ms` + (said === "deleted" ? "" : "\n" + procs())); if (alive(s.pid)) spawnSync("taskkill", ["/T", "/F", "/PID", String(s.pid)]); }
    }
  }));
  hogs.forEach((h) => h.kill()); console.log(`RAN level ${level}: ${n}, bad ${bad}`);
}
process.exit(0);
