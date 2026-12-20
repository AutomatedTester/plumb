// Plumb has three outcomes. A tool error (Plumb itself failed, or the daemon
// answered with a stub) is neither a pass nor a fail of the app under test.
import { PlumbError, PlumbToolError, type ErrorKind } from "../../client/ts/src/index.ts";

/** Daemon error kinds that are Plumb's failures, not the app's. */
const TOOL_KINDS: ReadonlySet<ErrorKind> = new Set(["tool_error", "not_implemented", "not_idle"]);

/** The detail of a tool error, or undefined if the error is the app's. */
export function toolErrorOf(error: unknown): string | undefined {
  if (error instanceof PlumbToolError) return error.message;
  if (error instanceof PlumbError && TOOL_KINDS.has(error.kind)) return error.message;
  return undefined;
}
