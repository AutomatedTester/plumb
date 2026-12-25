// Which daemon a suite's sessions run on: the one that runs the suite, when
// that is the spul the suite is for, or else one it starts.
import assert from "node:assert/strict";
import { existsSync, mkdirSync, mkdtempSync, rmSync, statSync, writeFileSync } from "node:fs";
import type { ChildProcess } from "node:child_process";
import { tmpdir } from "node:os";
import { basename, join } from "node:path";
import { after, test } from "node:test";
import { buildOf, onInputs, runningDaemon, stopDaemon, suiteDaemon } from "../src/daemon.ts";

const dir = mkdtempSync(join(tmpdir(), "suite-daemon-"));
after(() => rmSync(dir, { recursive: true }));

/** A repository in which Node.js stands in for spul, on any system: asked for
 * `up`, it runs the file of that name there. */
function fakeRepo(name: string, up: string): string {
  const repo = join(dir, name);
  mkdirSync(repo);
  writeFileSync(join(repo, "up"), up);
  return repo;
}

/** A file to be the build of. */
function fakeBuild(name: string): string {
  const path = join(dir, name);
  writeFileSync(path, "a build");
  return path;
}

const URL = "ws://127.0.0.1:4567";
const spul = fakeBuild("spul");

test("a suite uses the daemon that runs it", () => {
  assert.equal(runningDaemon({ SPUL_URL: URL, SPUL_BIN: spul, SPUL_DAEMON_BUILD: buildOf(spul) }), URL);
});

test("a build is its file's size and when it was last written, in milliseconds", () => {
  const { size, mtimeMs } = statSync(spul);
  assert.equal(buildOf(spul), `${size}-${Math.floor(mtimeMs)}`);
  assert.equal(buildOf(join(dir, "none")), undefined);
});

test("a suite for a spul built since its daemon started does not use that daemon", () => {
  const rebuilt = fakeBuild("rebuilt");
  const before = buildOf(rebuilt)!;
  writeFileSync(rebuilt, "another build");
  assert.equal(runningDaemon({ SPUL_URL: URL, SPUL_BIN: rebuilt, SPUL_DAEMON_BUILD: before }), undefined);
});

test("a daemon that does not say what it was built as is used only when no spul is named", () => {
  assert.equal(runningDaemon({ SPUL_URL: URL, SPUL_BIN: spul }), undefined);
  assert.equal(runningDaemon({ SPUL_URL: URL }), URL);
});

test("a copy of the repository that no daemon serves has none to use", () => {
  // What the gap lists set for tests they run in one (NO_DAEMON).
  const none = "ws://127.0.0.1:1";
  assert.equal(runningDaemon({ SPUL_URL: none, SPUL_BIN: spul, SPUL_DAEMON_BUILD: buildOf(spul) }), undefined);
  assert.equal(runningDaemon({ SPUL_URL: none }), undefined);
  assert.equal(runningDaemon({}), undefined);
});

test("a suite starts a daemon in its repository when it has none to use, and only then", async () => {
  // It says that it listens, and where it was started. Asked to stop, it
  // finishes what it is doing first.
  const repo = fakeRepo("serves", 'console.log("spul daemon listening on ws://started.test/" + require("node:path").basename(process.cwd())); process.stdin.resume().once("end", () => setTimeout(() => require("node:fs").writeFileSync("finished", ""), 100));');
  const children: ChildProcess[] = [];
  try {
    const shared = { SPUL_URL: URL, SPUL_BIN: spul, SPUL_DAEMON_BUILD: buildOf(spul) };
    assert.equal(await suiteDaemon(repo, children, shared), URL);
    assert.equal(children.length, 0);
    assert.equal(await suiteDaemon(repo, children, { ...process.env, SPUL_URL: undefined, SPUL_BIN: process.execPath }), `ws://started.test/${basename(repo)}`);
    assert.equal(children.length, 1);
  } finally {
    for (const child of children) await stopDaemon(child);
  }
  assert.ok(existsSync(join(repo, "finished")), "the daemon was not let finish");
  await stopDaemon(children[0]!); // It has ended, so there is nothing to wait for.
});

test("a session says which inputs its suite runs on, as a running daemon cannot know", () => {
  const hash = `sha256:${"a".repeat(64)}`;
  assert.deepEqual(onInputs({ test: "x::y" }, { SPUL_DEP_HASH: hash }), { test: "x::y", dep_hash: hash });
  assert.deepEqual(onInputs({ test: "x::y" }, {}), { test: "x::y" });
});

test("a daemon that stops before it listens says so", async () => {
  const broken = fakeRepo("broken", "process.exit(3);");
  await assert.rejects(suiteDaemon(broken, [], { ...process.env, SPUL_URL: undefined, SPUL_BIN: process.execPath }), /before listening/);
});
