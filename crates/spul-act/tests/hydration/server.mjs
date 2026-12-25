// Serves the app of app.mjs as a framework's server does: its HTML streams,
// with the framework's mark in it. Prints its URL once it listens.
//
// `/` is the app, `/never` one with a part that never gets what it waits for,
// `/broken` one whose script is not there, and `/plain` a page that no
// framework will hydrate. The names of MARKS are pages of other frameworks.
import { createServer } from "node:http";
import { fileURLToPath } from "node:url";
import { build } from "esbuild";
import { createElement } from "react";
import { renderToPipeableStream } from "react-dom/server";
import { App, Related } from "./app.mjs";

const { outputFiles } = await build({
  absWorkingDir: fileURLToPath(new URL(".", import.meta.url)),
  entryPoints: ["client.mjs"],
  bundle: true,
  splitting: true,
  format: "esm",
  outdir: "out",
  write: false,
  define: { "process.env.NODE_ENV": '"production"' },
});
const scripts = new Map(outputFiles.map((file) => [file.path.split(/[\\/]/).pop(), file.contents]));

/**
 * Pages that leave and set what other frameworks do, without them: what the
 * server sends, and what the page runs once it is live.
 */
const MARKS = {
  nuxt: [
    `<div id=__nuxt>BUTTON</div>
     <script type="application/json" data-ssr="true" id="__NUXT_DATA__">[]</script>
     <script>
       const app = { $nuxt: { isHydrating: true } };
       addEventListener("load", () => { document.getElementById("__nuxt").__vue_app__ = app; });
     </script>`,
    "app.$nuxt.isHydrating = false",
  ],
  sveltekit: [
    "<div>BUTTON</div><script>__sveltekit_1a2b3c = {};</script>",
    "history.scrollRestoration = 'manual'",
  ],
  astro: [
    `<astro-island ssr client="idle" opts='{"name":"Basket","value":true}'>BUTTON</astro-island>
     <astro-island ssr client="media" opts='{"name":"Menu","value":"(max-width: 1px)"}'><i>Menu</i></astro-island>
     <astro-island ssr client="visible" opts='{"name":"Far","value":true}'><p style="margin-top:9999px">Far</p></astro-island>`,
    "document.querySelector('astro-island').removeAttribute('ssr')",
  ],
  angular: [
    `<app-root ng-server-context="ssr" ngh="1">BUTTON<app-far ngh="0"></app-far></app-root>`,
    "{ const root = document.querySelector('app-root'); root.__ngContext__ = 1; root.removeAttribute('ngh'); }",
  ],
  solid: ["<div data-hk=0>BUTTON</div><script>_$HY = {};</script>", ""],
};

const marked = ([html, live]) => `<!doctype html><title>Shop</title>
${html.replace("BUTTON", "<button>Basket 0</button>")}
<script>
  addEventListener("load", () => {
    const tasks = new MessageChannel();
    const end = performance.now() + 150;
    tasks.port1.onmessage = () => {
      if (performance.now() < end) return tasks.port2.postMessage(null);
      let count = 0;
      const button = document.querySelector("button");
      button.onclick = () => { button.textContent = "Basket " + ++count; };
      ${live};
    };
    tasks.port2.postMessage(null);
  });
</script>`;

const server = createServer((request, response) => {
  const path = request.url.slice(1);
  const script = scripts.get(path);
  if (script) {
    response.setHeader("content-type", "text/javascript");
    return response.end(script);
  }
  response.setHeader("content-type", "text/html");
  if (MARKS[path]) return response.end(marked(MARKS[path]));
  if (path === "plain")
    return response.end("<!doctype html><title>Plain</title><button>Buy</button>");
  if (!["", "never", "broken"].includes(path)) {
    response.statusCode = 404;
    return response.end();
  }
  const reviews = new Promise((resolve) => setTimeout(resolve, 200, "4.5"));
  const never = path === "never" && Promise.resolve("never");
  const { pipe } = renderToPipeableStream(createElement(App, { reviews, never, Part: Related }), {
    bootstrapScriptContent: "self.__next_f = self.__next_f || [];",
    bootstrapModules: [path === "broken" ? "/gone.js" : "/client.js"],
    onShellReady: () => pipe(response),
  });
});
server.listen(0, "127.0.0.1", () => console.log(`http://127.0.0.1:${server.address().port}`));
