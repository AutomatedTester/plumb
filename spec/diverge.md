# The divergence contract

`timeline.diverge` (`DivergeParams`, `DivergeResult` in
[`protocol.schema.json`](protocol.schema.json)) aligns a run's timeline with
a baseline's and reports the first event that differs, in one line.

## The baseline

Without `baseline`, it is the accepted baseline: the last passing run of the
same test (`Run.test`) at the nearest ancestor commit (`Run.commit`) of the
run's commit, never chosen by branch name. With none, the call fails with
`not_found`.

## What is compared

The two timelines are walked in `seq` order, skipping events that never
take part:

- `frame` events, which are evidence and are reported in `frames`;
- network events marked `periodic` (declared polls);
- `clock` events of kind `escaped`, which are reported as nondeterminism.

Two events match when their `stream` is the same and their bodies are equal
after leaving out the fields that differ between any two runs:

- on every event: `seq`, `t`, `run` and `cause`;
- on the network stream: `request` (the browser's id), `duration_ms` and
  `from_cache`.
- on the clock stream, a `start` event's `wall` when its `mode` is `real`:
  a real clock starts at whatever the time was. A virtual clock's start is
  pinned, so it is compared in full.

Blob hashes (`response_body`, `request_body`, a `BlobRef`) compare as
values, so a changed body is a changed event. The first event that does not
match is `changed` when both runs have one there, `missing` when only the
baseline does, and `extra` when only the run does. `aligned` counts the
events matched before it.

## The reply

`line` is the one-line report CI prints for a failing test. `frames` gives
the frame events just before and after the difference in each run, by run,
seq and blob hash. `same_inputs` is true only when both runs have a
`dep_hash` and it is the same; when it is true and the outcomes differ, the
difference is undeclared nondeterminism, and `nondeterminism.escaped` names
the dependency that escaped where Plumb can tell (an escaped clock source,
a pass-through request).
