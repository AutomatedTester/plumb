// The pricing service is a Python project of its own (pricing/pyproject.toml,
// target py:checkout-pricing): Plumb's Python build adapter makes its
// environment at pricing/.venv, installs its dependencies and test extra
// there, and runs its unit tests with pytest. The checkout's Node.js tests
// and recordings only run the service, with that environment's interpreter.
import { existsSync } from "node:fs";
import { join } from "node:path";

export const PRICING = join(import.meta.dirname, "..", "pricing");

/** The interpreter of the environment in `dir`/.venv; throws, saying how
 * to build it, when there is none. */
export function venvPython(dir = PRICING): string {
  const python = join(dir, ".venv", process.platform === "win32" ? join("Scripts", "python.exe") : join("bin", "python"));
  if (!existsSync(python)) {
    throw new Error(
      `the pricing service has no environment at ${join(dir, ".venv")}: run \`plumb build py:checkout-pricing\` first`,
    );
  }
  return python;
}
