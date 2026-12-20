import { test } from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { join } from "node:path";
import { HttpSource } from "../src/source.ts";
import { fixtureIds, timelines } from "./helpers.ts";

const requested: string[] = [];
const fakeFetch = async (url: string | URL): Promise<Response> => {
  const path = String(url);
  requested.push(path);
  const prefix = "http://host/timelines/";
  if (!path.startsWith(prefix)) return new Response("no", { status: 404 });
  try {
    return new Response(await readFile(join(timelines, path.slice(prefix.length))));
  } catch {
    return new Response("missing", { status: 404, statusText: "Not Found" });
  }
};

const source = new HttpSource("http://host/timelines/", fakeFetch);

test("runs() reads the index and every run in its order", async () => {
  const runs = await source.runs();
  assert.deepEqual(runs.map((r) => r.id), fixtureIds());
  assert.equal(runs[0]?.outcome, "pass");
});

test("events() reads a run's event log", async () => {
  const events = await source.events("checkout-pass");
  assert.equal(events.length, 17);
  assert.equal(events.at(-1)?.seq, 16);
});

test("run ids are escaped in URLs", async () => {
  await assert.rejects(source.events("../index"), /404/);
  assert.ok(requested.includes("http://host/timelines/..%2Findex/events.jsonl"));
});

test("a failed fetch rejects with the URL and status", async () => {
  await assert.rejects(source.events("nope"), /timelines\/nope\/events.jsonl: 404 Not Found/);
});

test("blobUrl points at the content-addressed store", () => {
  assert.equal(
    source.blobUrl("sha256:07845ad4b0be020b36cee27719f49777b93b2328cf77a4c5c9b88e67df32229b"),
    "http://host/timelines/blobs/07845ad4b0be020b36cee27719f49777b93b2328cf77a4c5c9b88e67df32229b",
  );
  assert.throws(() => source.blobUrl("md5:abc"), /not a sha256/);
});

test("divergence() reads a run's first divergence from its baseline", async () => {
  const result = await source.divergence("checkout-fail");
  assert.equal(result?.baseline, "checkout-pass");
  assert.equal(result?.first?.event?.seq, 12);
});

test("divergence() is undefined for a run with no divergence recorded", async () => {
  assert.equal(await source.divergence("checkout-pass"), undefined);
});

test("divergence() rejects on any other failure", async () => {
  const broken = new HttpSource("http://host/timelines/", async () => new Response("boom", { status: 500, statusText: "Internal Server Error" }));
  await assert.rejects(broken.divergence("checkout-fail"), /500/);
});
