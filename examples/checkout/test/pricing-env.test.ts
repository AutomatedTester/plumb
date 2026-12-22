// The pricing service runs from the environment the Python build adapter
// makes at pricing/.venv (`plumb build py:checkout-pricing`).
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { PRICING, venvPython } from "../scripts/pricing.ts";

const bin = process.platform === "win32" ? join("Scripts", "python.exe") : join("bin", "python");

test("the pricing service's interpreter is the one in pricing/.venv", () => {
  const dir = mkdtempSync(join(tmpdir(), "pricing-"));
  try {
    const python = join(dir, ".venv", bin);
    mkdirSync(dirname(python), { recursive: true });
    writeFileSync(python, "");
    assert.equal(venvPython(dir), python);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("a missing environment says how to build it", () => {
  const dir = mkdtempSync(join(tmpdir(), "pricing-"));
  try {
    assert.throws(() => venvPython(dir), /plumb build py:checkout-pricing/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("the pricing service is the Python project in pricing/", () => {
  assert.equal(PRICING, join(import.meta.dirname, "..", "pricing"));
});
