// Builds and tests the pricing service, which is Python.
//
//   node scripts/python.ts        makes dist/pricing-venv and installs the
//                                 dependencies pricing/pyproject.toml lists,
//                                 with its test extra (pytest)
//   node scripts/python.ts test   then runs the service's unit tests with pytest
//
// The environment is rebuilt only when pyproject.toml or the interpreter
// changes. PLUMB_PYTHON
// names the interpreter that makes it (python3 on PATH by default). It and
// Python's bytecode cache live in dist/, which the build graph does not hash,
// so running the service never changes the package's inputs.
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";

export const PRICING = join(import.meta.dirname, "../pricing");
export const VENV = join(import.meta.dirname, "../dist/pricing-venv");
/** Where Python writes bytecode instead of __pycache__ beside the source. */
export const PYCACHE = join(import.meta.dirname, "../dist/pycache");
/** The interpreter inside the environment. */
export const VENV_PYTHON = join(VENV, process.platform === "win32" ? "Scripts/python.exe" : "bin/python");

function run(program: string, args: string[], cwd = PRICING): void {
  const result = spawnSync(program, args, { cwd, stdio: "inherit", env: { ...process.env, PYTHONPYCACHEPREFIX: PYCACHE } });
  if (result.error) throw new Error(`cannot run ${program}: ${result.error.message}`);
  if (result.status !== 0) throw new Error(`${program} ${args.join(" ")} exited with ${result.status}`);
}

/** Makes the environment unless it already matches pyproject.toml. */
export function ensureVenv(): void {
  const python = process.env["PLUMB_PYTHON"] ?? "python3";
  const version = spawnSync(python, ["-c", "import sys; print(sys.version_info >= (3, 11), sys.version.split()[0])"], { encoding: "utf8" });
  if (version.status !== 0) throw new Error(`cannot run ${python}: set PLUMB_PYTHON to a Python 3.11 or later`);
  const [recent, number] = version.stdout.trim().split(" ");
  if (recent !== "True") throw new Error(`${python} is Python ${number}; the pricing service needs 3.11 or later`);
  const pyproject = readFileSync(join(PRICING, "pyproject.toml"));
  const stamp = join(VENV, "plumb-pyproject.sha256");
  const hash = createHash("sha256").update(pyproject).update(`\n${python}\n${number}`).digest("hex");
  if (existsSync(stamp) && readFileSync(stamp, "utf8") === hash && existsSync(VENV_PYTHON)) return;
  rmSync(VENV, { recursive: true, force: true });
  run(python, ["-m", "venv", VENV]);
  // The dependencies only (and the test extra's): the service runs from
  // its source directory.
  const listed = spawnSync(
    VENV_PYTHON,
    ["-c", "import json, tomllib; p = tomllib.load(open('pyproject.toml', 'rb'))['project']; print(json.dumps(p['dependencies'] + p['optional-dependencies']['test']))"],
    { cwd: PRICING, encoding: "utf8" },
  );
  if (listed.status !== 0) throw new Error(`cannot read pyproject.toml's dependencies: ${listed.stderr}`);
  const dependencies = JSON.parse(listed.stdout) as string[];
  run(VENV_PYTHON, ["-m", "pip", "install", "--quiet", "--disable-pip-version-check", ...dependencies]);
  writeFileSync(stamp, hash);
}

if (import.meta.main) {
  ensureVenv();
  if (process.argv[2] === "test") run(VENV_PYTHON, ["-m", "pytest", "--quiet", "-p", "no:cacheprovider"]);
}
