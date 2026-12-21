# The divergence contract

`timeline.diverge` (`DivergeParams`, `DivergeResult` in
[`protocol.schema.json`](protocol.schema.json)) aligns a run's timeline with
a baseline's and reports the first event that differs, in one line.

## The baseline

Without `baseline`, it is the accepted baseline: the last passing run of the
same test (`Run.test`) on the same platform (`Run.platform`, web when
absent) at the nearest ancestor commit (`Run.commit`) of the run's commit,
never chosen by branch name. With none, the call fails with `not_found`.

## What is compared

The two timelines are walked in `seq` order, skipping events that never
take part:

- `frame` events, which are evidence and are reported in `frames`;
- network events marked `periodic` (declared polls);
- `clock` events of kind `escaped`, which are reported as nondeterminism;
- service events that belong to declared periodic work (a job or request
  whose name is a service's `periodic` entry);
- `span` events, spans imported over OTLP, which run on real time and may
  be sampled: they are detail under the events they hang from, never
  compared ([services.md](services.md)).

Two events match when their `stream` is the same and their bodies are equal
after leaving out the fields that differ between any two runs:

- on every event: `seq`, `t`, `run` and `cause`, and in `origin` the
  trace ids (`trace_id`, `span_id`, `parent_span_id`); `origin.process`
  is compared;
- on the network stream: `request` (the browser's id), `duration_ms` and
  `from_cache`;
- on the service stream: `duration_ms`, and a job's `id`, which queues
  number as they like.
- on the network stream, each run's own app origin in `url`: the origin
  of the run's first `http` or `https` request (the page its first
  `app.open` loaded), without userinfo and in lowercase, reads as `{app}`,
  as tapes store it, so runs that serve the app on different ports
  compare. Only a whole origin is replaced.
- on the clock stream, a `start` event's `wall` when its `mode` is `real`:
  a real clock starts at whatever the time was. A virtual clock's start is
  pinned, so it is compared in full.

When both runs are on a virtual clock (their `clock` `start` event has
`mode` `virtual`), events that follow one another with the same `t` and
the same `cause` (no `cause` counts as the same) form a block. The block's
network events are concurrent: their order is the browser's, not the
app's. They are one group, even with other events between them, compared
as a whole without regard to order, so two groups match when every event
in one matches its own event in the other. The group comes first, then the
block's other events in `seq` order. A real clock gives no two events the
same `t` on purpose, so there every event stands alone.

Tree events compare by the tree they leave, not by how the probe split
changes into diffs, which follows real frame timing. Where the tree is
known after a tree event (after a full snapshot, or a diff whose first op
is `root`, and the diffs that apply after it), the event compares as the
whole tree without node ids, and its versions do not count. A tree event
followed at once by another tree event with the same `cause` (no `cause`
counts as the same), both leaving a known tree, is not compared: the
later one carries the tree they reach together. Any other event between
them keeps both, so a state the app shows and takes back still counts.
Where the tree is not known (no root yet, an op that does not apply), a
diff compares by its `ops` alone. A body stored as a blob, such as the
evidence snapshot at a failure, compares by its hash and leaves the tree
as it was. A divergence in a tree names the first place the two trees
differ.

Blob hashes (`response_body`, `request_body`, a `BlobRef`) compare as
values, so a changed body is a changed event. The first event that does not
match is `changed` when both runs have one there, `missing` when only the
baseline does, and `extra` when only the run does. In a group that does not
match, it is the first event in `seq` order left without a match in its
own run, paired with the baseline's first unmatched event when both runs
have one. `aligned` counts the events matched before it, including those
matched in its group. When the run without an event is inside a group,
its frames are those around the end of its group.

## Following the cause

When the first differing event has an `origin`, the reply names its
`process`, and `causes` walks back through its trace. The trace is
followed within each run (the events before it with its `trace_id` in
that run), and the two runs' events are paired by the alignment above,
never by trace id. Of those, it lists the ones that differ
too, in the same way as above, each as its process, a one-line report and
its `seq` in each run. The list runs from the nearest cause to the deepest,
so a changed total on screen reads as the pricing service's response that
changed and then the query behind it that returned another row. Each
`Cause` names an event that exists in at least one run. An event with no
origin has no `causes`.

## The reply

`line` is the one-line report CI prints for a failing test. `frames` gives
the frame events just before and after the difference in each run, by run,
seq and blob hash. `same_inputs` is true only when both runs have a
`dep_hash` and it is the same; when it is true and the outcomes differ, the
difference is undeclared nondeterminism, and `nondeterminism.escaped` names
the dependency that escaped where Plumb can tell (an escaped clock source,
a pass-through request).
