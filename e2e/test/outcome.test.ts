// A tool error is never a pass or a fail: the harness must tell Plumb's own
// failures apart from the live view's.
import { test } from "node:test";
import assert from "node:assert/strict";
import { PlumbError, PlumbFailure, PlumbToolError, type ErrorKind } from "../../client/ts/src/index.ts";
import { toolErrorOf } from "../src/outcome.ts";

const protocolError = (kind: ErrorKind) =>
  new PlumbError({ code: -32000, message: `${kind} happened`, data: { kind, candidates: [], next: [] } });

test("tool errors and daemon stubs are tool errors", () => {
  assert.equal(toolErrorOf(new PlumbToolError("browser gone")), "browser gone");
  assert.equal(toolErrorOf(protocolError("tool_error")), "tool_error happened");
  assert.equal(toolErrorOf(protocolError("not_implemented")), "not_implemented happened");
  assert.equal(toolErrorOf(protocolError("not_idle")), "not_idle happened");
});

test("failures and locator errors are the app's, so they fail the test", () => {
  assert.equal(toolErrorOf(new PlumbFailure("no heading")), undefined);
  assert.equal(toolErrorOf(protocolError("not_found")), undefined);
  assert.equal(toolErrorOf(protocolError("ambiguous")), undefined);
  assert.equal(toolErrorOf(new Error("assertion")), undefined);
});
