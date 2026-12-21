// A tool error is never a pass or a fail: the harness must tell Plumb's own
// failures apart from the live view's.
import { test } from "node:test";
import assert from "node:assert/strict";
import { PlumbError, PlumbFailure, PlumbToolError, type ErrorKind } from "../../client/ts/src/index.ts";
import { evidenceNote, evidenceOf, toolErrorOf } from "../src/outcome.ts";

const protocolError = (kind: ErrorKind) =>
  new PlumbError({ code: -32000, message: `${kind} happened`, data: { kind, candidates: [], next: [] } });

test("tool errors and daemon stubs are tool errors", () => {
  assert.equal(toolErrorOf(new PlumbToolError("browser gone")), "browser gone");
  assert.equal(toolErrorOf(protocolError("tool_error")), "tool_error happened");
  assert.equal(toolErrorOf(protocolError("not_implemented")), "not_implemented happened");
  assert.equal(toolErrorOf(protocolError("not_idle")), "not_idle happened");
});

test("a capability the session was not granted is a tool error, not the app's failure", () => {
  // spec/agents.md: the session was set up without what the test needs.
  assert.equal(toolErrorOf(protocolError("capability_denied")), "capability_denied happened");
});

test("failures and locator errors are the app's, so they fail the test", () => {
  assert.equal(toolErrorOf(new PlumbFailure("no heading")), undefined);
  assert.equal(toolErrorOf(protocolError("not_found")), undefined);
  assert.equal(toolErrorOf(protocolError("ambiguous")), undefined);
  assert.equal(toolErrorOf(new Error("assertion")), undefined);
});

/** A run's events, served a page of `size` at a time like timeline.query. */
function pages(streams: [number, string][], size: number) {
  return {
    run: "r-7",
    async timeline(options: { streams?: string[]; from_seq?: number }) {
      const wanted = streams.filter(([seq, stream]) => seq >= (options.from_seq ?? 0) && (options.streams ?? [stream]).includes(stream));
      const page = wanted.slice(0, size);
      const rest = wanted[size];
      return {
        events: page.map(([seq, stream]) => ({ seq, stream })),
        bytes: 0,
        ...(rest ? { next_seq: rest[0] } : {}),
      };
    },
  };
}

test("a failure's evidence is the run's last frame and the tree after it", async () => {
  const run: [number, string][] = [
    [0, "tree"], [1, "action"], [2, "frame"], [3, "action"], [4, "frame"], [5, "tree"], [6, "log"],
  ];
  assert.deepEqual(await evidenceOf(pages(run, 2)), { run: "r-7", frame: 4, tree: 5 });
});

test("a run with no frame names only the run", async () => {
  assert.deepEqual(await evidenceOf(pages([[0, "tree"], [1, "action"]], 5)), { run: "r-7" });
  assert.equal(await evidenceOf({ run: undefined, timeline: () => Promise.reject(new Error("no run")) }), undefined);
});

test("the note says where to open the frame in the live view", () => {
  assert.equal(
    evidenceNote({ run: "r-7", frame: 4, tree: 5 }, "/work/plumb"),
    "evidence: run r-7, frame event 4, tree event 5; open it with `plumb view` in /work/plumb at #run=r-7&event=5",
  );
  assert.equal(evidenceNote({ run: "r-7" }), "evidence: run r-7 (no frame recorded)");
  assert.equal(
    evidenceNote({ run: "r-7", frame: 4 }),
    "evidence: run r-7, frame event 4; open it in the daemon's live view at #run=r-7&event=4",
  );
});

test("reading the evidence stops if the daemon's pages stop advancing", { timeout: 2000 }, async () => {
  const stuck = {
    run: "r-7",
    timeline: async () => ({ events: [{ seq: 2, stream: "frame" }], next_seq: 0 }),
  };
  assert.deepEqual(await evidenceOf(stuck), { run: "r-7", frame: 2 });
});
