import { findPostgres, startPostgres } from "./scripts/postgres.ts";
const { bin } = findPostgres(); let n = 0, bad = 0; const until = Date.now() + 240000; let slow = 0;
const warn = console.warn; console.warn = (m) => { bad++; warn(m); };
await Promise.all(Array.from({ length: 5 }, async () => { while (Date.now() < until) { const s = await startPostgres(bin); await new Promise((ok) => setTimeout(ok, Math.random() * 500)); const t = Date.now(); try { s.stop(); } catch (e) { bad++; console.log(e.message); } slow = Math.max(slow, Date.now() - t); n++; } }));
console.log(`MANY ${n}, bad ${bad}, slowest stop ${slow} ms`);
