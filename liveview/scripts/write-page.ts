// Writes dist/index.html, the live view's page, for servers that are not
// this package's own (`plumb view` serves it with the built scripts).
// Runs as part of `npm run build -w liveview`.

import { writeFileSync, mkdirSync } from "node:fs";
import { page } from "../src/server.ts";

mkdirSync(new URL("../dist/", import.meta.url), { recursive: true });
writeFileSync(new URL("../dist/index.html", import.meta.url), page());
