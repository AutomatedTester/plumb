// Starts and stops servers under load; when the directory stays held, says by whom and how long.
import { spawnSync, spawn } from "node:child_process";
import { rmSync, mkdtempSync, readFileSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
const bin = process.env.SPUL_POSTGRES_BIN, end = Date.now() + Number(process.argv[2]) * 1000;
const hogs = Array.from({ length: Number(process.argv[3]) }, () => spawn(process.execPath, ["-e", "for(;;);"]));
const port = () => new Promise((ok) => { const s = createServer().listen(0, "127.0.0.1", () => { const p = s.address().port; s.close(() => ok(p)); }); });
const must = (p, a, o = {}) => { const r = spawnSync(join(bin, p), a, { encoding: "utf8", ...o }); if (r.status !== 0) throw new Error(`${p} ${r.status} ${r.stderr}`); };
const alive = (pid) => { try { process.kill(pid, 0); return true; } catch { return false; } };
const procs = () => spawnSync("powershell", ["-NoProfile", "-Command", "Get-CimInstance Win32_Process | Where-Object { $_.Name -match 'postgres|pg_ctl|cmd.exe|psql' } | ForEach-Object { \"$($_.ProcessId) parent $($_.ParentProcessId) $($_.Name) $($_.CommandLine)\" }"], { encoding: "utf8" }).stdout;
let n = 0, held = 0; const waits = [], lived = [];
while (Date.now() < end) {
  n++;
  const dir = mkdtempSync(join(tmpdir(), "try-pg-")), data = join(dir, "data"), p = await port();
  must("initdb", ["--pgdata", data, "--username", "postgres", "--auth", "trust", "--no-sync", "--encoding", "UTF8", "--locale", "C"]);
  must("pg_ctl", ["--pgdata", data, "--log", join(dir, "log"), "--options", `-p ${p} -c listen_addresses=127.0.0.1 -c fsync=off`, "--wait", "start"], { stdio: "ignore" });
  must("psql", ["--no-psqlrc", "--dbname", `postgres://postgres@127.0.0.1:${p}/postgres`, "--command", "CREATE DATABASE a"]);
  const pid = Number(readFileSync(join(data, "postmaster.pid"), "utf8").split("\n")[0]);
  must("pg_ctl", ["--pgdata", data, "--mode", "immediate", "--wait", "stop"]);
  const stopped = Date.now(), after = alive(pid);
  let first, said = false, gone = after ? undefined : 0;
  for (;;) {
    if (gone === undefined && !alive(pid)) gone = Date.now() - stopped;
    try { rmSync(dir, { recursive: true, force: true }); break; } catch (e) {
      first ??= `${e.code} ${e.syscall} ${e.path.replace(dir, "")}`;
      if (!said && Date.now() - stopped > 1500) { said = true; console.log(`HELD ${n} after ${Date.now() - stopped} ms, ${first}, postmaster ${pid} alive ${alive(pid)}\n${procs()}LOG ${(() => { try { return readFileSync(join(dir, "log"), "utf8").slice(-900); } catch (x) { return x.code; } })()}`); }
      if (Date.now() - stopped > 120000) { console.log("NEVER", first); break; }
      await new Promise((ok) => setTimeout(ok, 20));
    }
  }
  const w = Date.now() - stopped; waits.push(w); lived.push(gone ?? w); if (first) held++;
}
hogs.forEach((h) => h.kill());
const top = (a) => a.sort((x, y) => y - x).slice(0, 8).join(" ");
console.log(`RAN ${n} held ${held} longest until deleted ${top(waits)} | postmaster outlived stop by ${top(lived)}`);
process.exit(0);
