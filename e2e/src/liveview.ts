// The live view, described by meaning. Every locator here is a role and an
// accessible name, so the suite reads like what a person sees.
import type { Element, Session } from "../../client/ts/src/index.ts";

export type Outcome = "pass" | "fail" | "tool_error" | "running";
export type Stream = "action" | "tree" | "network" | "log" | "clock" | "frame";

export class LiveView {
  readonly session: Session;
  constructor(session: Session) {
    this.session = session;
  }

  title(): Element { return this.session.app.heading("Plumb live view"); }
  runs(): Element { return this.session.app.navigation("Runs"); }
  run(id: string): Element { return this.runs().button(id); }
  runHeading(id: string): Element { return this.session.app.heading(`Run ${id}`); }
  outcome(outcome: Outcome): Element { return this.session.app.status(`Outcome: ${outcome}`); }

  stream(stream: Stream): Element { return this.session.app.role("group", "Streams").checkbox(stream); }

  events(): Element { return this.session.app.table("Events"); }
  event(seq: number): Element { return this.events().button(`Event ${seq}`); }

  /** The detail of the selected event. */
  detail(seq: number): Element { return this.session.app.region(`Event ${seq}`); }
  tree(seq: number): Element { return this.detail(seq).list("Semantic tree"); }
  /** A node of the semantic tree at an event, as `role "name"` (and `= "value"`). */
  node(seq: number, role: string, name: string, value?: string): Element {
    const label = `${role} ${JSON.stringify(name)}${value === undefined ? "" : ` = ${JSON.stringify(value)}`}`;
    return this.tree(seq).role("listitem", label);
  }
  frame(seq: number, recordedAt: number): Element { return this.detail(seq).img(`Frame from event ${recordedAt}`); }

  /** The first divergence of the open run from its baseline. */
  divergence(baseline: string): Element { return this.session.app.region(`First divergence from ${baseline}`); }
  divergenceNote(baseline: string, text: string): Element { return this.divergence(baseline).role("note", text); }
  showDivergentEvent(baseline: string, seq: number): Element { return this.divergence(baseline).button(`Show event ${seq}`); }
  divergenceFrame(baseline: string, name: string): Element { return this.divergence(baseline).img(name); }

  network(): Element { return this.session.app.table("Network log"); }
  exchange(seq: number, method: string, url: string, status: number, ms: number): Element {
    return this.network().row(`Event ${seq} ${method} ${url} ${status} ${ms} ms`);
  }
}
