// The browser entry point: loads runs from the timelines directory next to
// the page and keeps the view, the state and the location hash in step.
import { mount } from "./dom.ts";
import { HttpSource } from "./source.ts";
import { formatHash, initial, loaded, parseHash, render, update, type State } from "./view.ts";
import type { Msg } from "./vnode.ts";

const root = document.getElementById("app")!;
const source = new HttpSource(new URL("timelines/", document.baseURI).href);
let state: State = initial();
/** Counts run loads, so only the latest one is shown. */
let loads = 0;

function show(next: State): void {
  try {
    mount(root, render(next, (hash) => source.blobUrl(hash)), dispatch);
    state = next;
  } catch (e) {
    // A malformed timeline must not freeze the view: say what went wrong.
    state = { ...state, error: `Could not show this: ${(e as Error).message}` };
    mount(root, render(state, (hash) => source.blobUrl(hash)), dispatch);
  }
  const hash = formatHash(state);
  if (hash !== location.hash && !(hash === "" && location.hash === "")) history.replaceState(null, "", hash || location.pathname);
}

async function openRun(id: string, seq?: number): Promise<void> {
  const run = state.runs.find((r) => r.id === id);
  if (!run) return show({ ...state, error: `No run named ${id}` });
  const load = ++loads;
  try {
    // A divergence that cannot be read must not hide the run itself.
    const [events, divergence] = await Promise.all([
      source.events(id),
      source.divergence(id).catch((e: unknown) => ({ error: (e as Error).message })),
    ]);
    if (load !== loads) return; // a later choice has superseded this one
    // Read state after the await, so changes made while loading are kept.
    // loaded() starts a fresh state for the run, clearing any earlier error.
    let next = loaded(state, run, events, divergence);
    if (seq !== undefined) next = update(next, { type: "event", seq });
    show(next);
  } catch (e) {
    if (load !== loads) return;
    show({ ...state, error: `Could not load run ${id}: ${(e as Error).message}` });
  }
}

function dispatch(msg: Msg): void {
  if (msg.type === "run") void openRun(msg.id);
  else show(update(state, msg));
}

async function start(): Promise<void> {
  // Read the deep link before the first render rewrites the hash.
  const { run, event } = parseHash(location.hash);
  show(state);
  try {
    show({ ...state, runs: await source.runs() });
  } catch (e) {
    return show({ ...state, error: `Could not load runs: ${(e as Error).message}` });
  }
  if (run) await openRun(run, event);
  addEventListener("hashchange", () => {
    if (location.hash === formatHash(state)) return;
    const wanted = parseHash(location.hash);
    if (wanted.run) void openRun(wanted.run, wanted.event);
  });
}

void start();
