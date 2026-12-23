// End to end across languages: the TypeScript client against the Rust mock
// server. CI builds the binary and sets SPUL_BIN; locally, run
// `cargo build -p spul` and set SPUL_BIN=target/debug/spul.
import { test, after } from "node:test";
import assert from "node:assert/strict";
import { spawn, type ChildProcess } from "node:child_process";
import { createInterface } from "node:readline";
import { SpulClient, SpulError } from "../src/index.ts";

const bin = process.env["SPUL_BIN"];
const children: ChildProcess[] = [];
after(() => children.forEach((c) => c.kill()));

async function startMock(): Promise<string> {
  const child = spawn(bin!, ["mock-server", "--listen", "127.0.0.1:0"], { stdio: ["ignore", "pipe", "inherit"] });
  children.push(child);
  const lines = createInterface({ input: child.stdout! });
  for await (const line of lines) {
    const match = /listening on (ws:\/\/\S+)/.exec(line);
    if (match) return match[1]!;
  }
  throw new Error("mock server exited before listening");
}

test("the client talks to the Rust mock server", { skip: bin ? false : "set SPUL_BIN to run" }, async () => {
  const client = await SpulClient.connect(await startMock());
  try {
    const { session } = await client.call("session.new", {});
    assert.equal(session, "mock-session-1");
    const tree = await client.call("tree.get", { session });
    assert.equal(tree.root.children[0]?.name, "Payment");
    await assert.rejects(
      client.call("act.perform", { session, intent: "tap", locator: { handle: "" } }),
      (e: unknown) => e instanceof SpulError && e.kind === "invalid_params",
    );
  } finally {
    client.close();
  }
});
