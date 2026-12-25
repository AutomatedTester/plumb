// When a page that a server rendered has become live. Until a framework has
// attached its handlers to the server's markup (hydrated it), a tap there
// does nothing, or what the bare HTML says. No event says when that is over,
// so this reads what each framework itself leaves in the page and sets.

/** The busy reason while the server's markup is not live yet. */
export const HYDRATION = "hydration";

/**
 * How many frames of nothing else going on, and no progress, end the wait: a
 * second. By then the framework is not coming, or waits for what is not.
 */
export const STALLED_FRAMES = 60;

/** A page's state, for one framework. */
type State =
  /** Its server rendered the page, and it has yet to start in it. */
  | "marked"
  /** How many parts have yet to become live. */
  | number
  /** It is there, and says nothing this knows how to read. */
  | { unknown: string }
  /** Nothing of its own is in the page. */
  | undefined;

interface Framework {
  /** As its people write it. */
  name: string;
  state: (win: Page) => State;
  /** The parts it puts off until something an input does not bring about. */
  late?: (win: Page) => string[];
}

type Fields = Record<string, unknown>;
type Page = Window & Fields;

const field = (of: unknown, ...names: string[]): unknown =>
  names.reduce<unknown>((at, name) => (at as Fields | null | undefined)?.[name], of);

/** Where an app can be in a page: a container of its own, or all of it. */
function places(win: Page): object[] {
  const doc = win.document;
  const body = doc.body ? [doc.body, ...Array.from(doc.body.children)] : [];
  return [doc, ...body, ...Array.from(doc.querySelectorAll("astro-island"))];
}

/**
 * A fiber, React's record of an element. A root's first is in
 * `container.__reactContainer$<random>`, and one of a boundary whose markup is
 * the server's still has `memoizedState.dehydrated`.
 */
interface Fiber {
  tag: number;
  memoizedState: { isDehydrated?: unknown; dehydrated?: unknown } | null;
  child: Fiber | null;
  sibling: Fiber | null;
  return: Fiber | null;
}

/** The tags of the fibers that hydrate on their own: Suspense and Activity. */
const BOUNDARIES = [13, 31];

function dehydrated(root: Fiber): number {
  let count = 0;
  let at: Fiber | null = root;
  while (at) {
    if (BOUNDARIES.includes(at.tag) && at.memoizedState?.dehydrated) count++;
    if (at.child) {
      at = at.child;
      continue;
    }
    while (at && at !== root && !at.sibling) at = at.return;
    at = at === root ? null : (at?.sibling ?? null);
  }
  return count;
}

const REACT: Framework = {
  name: "React",
  state(win) {
    let parts: number | undefined;
    for (const place of places(win)) {
      // Before React 18 a page was live once `hydrate` returned.
      if ("_reactRootContainer" in place) parts ??= 0;
      const key = Object.keys(place).find((key) => key.startsWith("__reactContainer$"));
      const root = field(place, key ?? "", "stateNode", "current") as Fiber | undefined;
      if (!root || "_reactRootContainer" in place) continue;
      const whole = root.memoizedState?.isDehydrated;
      if (typeof whole !== "boolean") return { unknown: "a version of React it does not know" };
      parts = (parts ?? 0) + (whole ? 1 : dehydrated(root));
    }
    if (parts !== undefined) return parts;
    // Next.js (its app and its pages), and React Router and Remix.
    const marks = ["__next_f", "__reactRouterContext", "__remixContext"];
    const marked = marks.some((mark) => win[mark]) || win.document.getElementById("__NEXT_DATA__");
    return marked ? "marked" : undefined;
  },
};

const NUXT: Framework = {
  name: "Nuxt",
  state(win) {
    const data = win.document.getElementById("__NUXT_DATA__");
    if (data?.dataset["ssr"] !== "true") return undefined;
    const app = places(win)
      .map((place) => field(place, "__vue_app__"))
      .find(Boolean);
    if (!app) return "marked";
    const hydrating = field(app, "$nuxt", "isHydrating");
    if (typeof hydrating !== "boolean") return { unknown: "a version of Nuxt it does not know" };
    return hydrating ? 1 : 0;
  },
};

const SVELTEKIT: Framework = {
  name: "SvelteKit",
  state(win) {
    const started = Object.keys(win).some((key) => key.startsWith("__sveltekit_"));
    if (!started) return undefined;
    // Its router starts right after it has hydrated the page, and first takes
    // over scrolling. Nothing else it leaves can be seen from outside.
    return win.history.scrollRestoration === "manual" ? 0 : "marked";
  },
};

/** An island of Astro's: a part with a framework of its own, or none. */
const islands = (win: Page) =>
  Array.from(win.document.querySelectorAll("astro-island[ssr]")).map((island) => {
    const when = island.getAttribute("client");
    let value: unknown;
    try {
      value = field(JSON.parse(island.getAttribute("opts") ?? ""), "value");
    } catch {
      // Not a way of Astro's own to say when.
    }
    // The island has no box of its own.
    const seen = Array.from(island.children).some((part) => {
      const { top, left, bottom, right } = part.getBoundingClientRect();
      return bottom > 0 && right > 0 && top < win.innerHeight && left < win.innerWidth;
    });
    const now =
      when === "load" ||
      when === "idle" ||
      when === "only" ||
      (when === "visible" && seen) ||
      (when === "media" && win.matchMedia(String(value)).matches);
    const why = typeof value === "string" ? `client:${when}="${value}"` : `client:${when}`;
    return { now, late: !now && when !== "visible", why };
  });

const ASTRO: Framework = {
  name: "Astro",
  state(win) {
    if (!win.document.querySelector("astro-island")) return undefined;
    return islands(win).filter((island) => island.now).length;
  },
  late: (win) => islands(win).flatMap((island) => (island.late ? [island.why] : [])),
};

const ANGULAR: Framework = {
  name: "Angular",
  state(win) {
    const roots = Array.from(win.document.querySelectorAll("[ng-server-context]"));
    if (roots.length === 0) return undefined;
    // An element has `ngh` until it is hydrated. One in a deferred block
    // keeps it, and has the taps on it replayed once it is live. A root that
    // never had it is drawn afresh.
    const dead = roots.filter((root) => root.hasAttribute("ngh") || !("__ngContext__" in root));
    return dead.length > 0 ? "marked" : 0;
  },
};

const SOLID: Framework = {
  name: "Solid",
  state: (win) => (win["_$HY"] ? { unknown: "Solid leaves nothing that says so" } : undefined),
};

const FRAMEWORKS = [REACT, NUXT, SVELTEKIT, ASTRO, ANGULAR, SOLID];

/** What `trackHydration` needs of the idle probe. */
export interface Watch {
  /** Whether any pending work's reason is one of these. */
  pending: (which: (reason: string) => boolean) => boolean;
  addCheck: (check: () => string[]) => void;
  recheck: () => void;
  /** Runs this after the next frame, as no work of the page. */
  later: (cb: () => void) => void;
  warn: (text: string) => void;
  unknown: (framework: string, detail: string) => void;
}

/**
 * Keeps the page busy with HYDRATION from its load event until each framework
 * in it has hydrated what the server sent. A page that no framework will
 * hydrate is not looked at again.
 */
export function trackHydration(target: Window, watch: Watch): void {
  const win = target as Page;
  /** Unset until the page has loaded: that keeps it busy, and it may still grow. */
  let waiting: boolean | undefined;
  let left = FRAMEWORKS;
  let last = "";
  let still = 0;

  const look = () => {
    // `pending` runs the check below.
    waiting = true;
    const states = left.map((framework) => ({ framework, state: framework.state(win) }));
    const unknown = states.filter(({ state }) => typeof state === "object");
    for (const { framework, state } of unknown) {
      watch.unknown(framework.name.toLowerCase(), (state as { unknown: string }).unknown);
    }
    const open = states.filter(
      ({ state }) => state === "marked" || (typeof state === "number" && state > 0),
    );
    for (const { framework } of states.filter((one) => !open.includes(one))) {
      for (const why of framework.late?.(win) ?? []) {
        watch.warn(
          `${framework.name} hydrates a part of the page later (${why}): a tap there does nothing until then`,
        );
      }
    }
    left = open.map(({ framework }) => framework);
    const now = JSON.stringify(open.map(({ state }) => state));
    still = now === last && !watch.pending((reason) => reason !== HYDRATION) ? still + 1 : 0;
    last = now;
    if (still >= STALLED_FRAMES) {
      for (const { framework, state } of open) {
        watch.warn(
          state === "marked"
            ? `${framework.name} has not started in a page its server rendered: its controls may be dead`
            : `${framework.name} has yet to hydrate ${String(state)} part${state === 1 ? "" : "s"} of the page and nothing is left to wait for: controls there may be dead`,
        );
      }
      left = [];
    }
    waiting = left.length > 0;
    // Hydrating says nothing as it goes on: look again after a frame.
    if (waiting) watch.later(look);
    else watch.recheck();
  };

  watch.addCheck(() => {
    if (waiting === undefined && win.document?.readyState === "complete") {
      look();
    }
    return waiting ? [HYDRATION] : [];
  });
}
