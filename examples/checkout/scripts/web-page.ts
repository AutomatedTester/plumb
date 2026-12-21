// Copies the web client's page into dist/web beside its compiled script.
// Runs as part of `npm run build -w @plumb/checkout`.
import { copyFileSync, mkdirSync } from "node:fs";
import { join } from "node:path";

const out = join(import.meta.dirname, "../dist/web");
mkdirSync(out, { recursive: true });
copyFileSync(join(import.meta.dirname, "../web/index.html"), join(out, "index.html"));
