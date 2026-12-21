// The entry Plumb loads into a Node.js service with
// `NODE_OPTIONS=--import=<this file>`. Its top-level await holds the
// application back until the daemon has welcomed the probe (or the probe
// has given up), so the clock is in place before any application code
// reads it. See spec/probe.md, "Service probes".

import { start } from "./service.ts";

await start({ env: process.env });
