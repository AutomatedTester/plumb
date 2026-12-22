---
name: plumb-read-divergence
description: Finds the cause of a red test, or of a run that changed on the same inputs, from the first event that differs. Use when a test fails under Plumb, or passes with a note about nondeterminism, before changing any code.
---
# Read a first divergence

Plumb keeps a timeline of every test's run. When one goes wrong, it compares
the run with the last one that passed and gives the first event that differs,
with what caused it. That is the bug report. Start there, not from the
assertion that failed, which is often far from the cause.

## Steps

1. **Find the run.** The `{{field test.run items.reason}}` of the test's item
   names it: "first divergence from <baseline> in run <run>". Without a
   result yet, {{call test.run {"selection": "affected"}}}.
2. **Find what to compare it with.** If the reason says that the run "has no
   accepted baseline", it says why:
   - it records no commit: you have changed files that are not committed, so
     Plumb cannot tell what the run came from. Commit them on a branch of your
     own and {{call test.run {"selection": "affected"}}}. If you may not
     commit, give the last passing run you know as
     `{{param timeline.diverge baseline}}` in the next step.
   - no passing run at its commit or an ancestor: the test is new, or never
     ran here. There is nothing to compare with. Read the run itself, as in
     step 5.
3. **Ask where they part.** {{call timeline.diverge {"run": "<run>"}}}.
   - `{{field timeline.diverge first.line}}` says it in one line.
   - `{{field timeline.diverge first.kind}}` is
     `{{value timeline.diverge first.kind changed}}`,
     `{{value timeline.diverge first.kind missing}}` (only the baseline has
     the event) or `{{value timeline.diverge first.kind extra}}` (only this
     run has it).
   - `{{field timeline.diverge same_inputs}}` decides what you look for. When
     it is false, look for the change that did this. When it is true, no
     change did: the app depends on something it did not declare, such as
     random bytes, the real time or the order of a race.
   - An `{{field timeline.diverge outcome}}` of
     `{{value timeline.diverge outcome same}}` means that the app did what it
     did before, so the test's own expectation has changed.
4. **Go to the deepest cause.** `{{field timeline.diverge first.causes}}` runs
   from the nearest cause to the deepest. Take the last one: its
   `{{field timeline.diverge first.causes.process}}` is where to look, and its
   `{{field timeline.diverge first.causes.line}}` what differs there. The same
   call can be listed more than once, for each time it was made. Without
   causes, the first difference is the cause, in
   `{{field timeline.diverge first.process}}`. Read any
   `{{field timeline.diverge handles}}` with {{tool handle.read}}: the chain
   was cut there.
5. **Look at what led to it.** Read a few events before that cause's
   `{{field timeline.diverge first.causes.seq}}`:
   {{call timeline.query {"run": "<run>", "from_seq": "<from>", "to_seq": "<to>"}}}.
   They name the request, query or job the code was in. To see the screen
   before, read `{{field timeline.diverge first.frames.before.handle}}` with
   {{tool handle.read}}; the frame after it has one too.
6. **Fix the cause.** Change the code of that process, at that request or
   query, not the place where it showed. When the inputs were the same, take
   the dependency away, or use a source that Plumb controls: the language's
   ordinary clock and random numbers, not the operating system's random
   bytes.
7. **Try the fix from there.** A fork replays the test up to a point against
   the code as it is now, in seconds.
   {{call session.fork {"run": "<run>", "seq": "<seq>", "capabilities": ["fork"]}}}
   with the first difference's `{{field timeline.diverge first.event.seq}}`
   stops just before the action it came from. Do that action with
   {{tool act.perform}}, check what the test expects with
   {{tool assert.state}}, and end it with {{tool session.end}}. Skip this
   when the inputs were the same: one good run shows nothing there.
8. **Run the tests again.** {{call test.run {"selection": "affected"}}}. When
   the inputs were the same, commit the fix and
   {{call test.run {"selection": "all"}}} twice: only the second has a run to
   be compared with. It must pass with no reason beside it.

{{only cli}}
A fork is a session, so it needs one daemon for all its commands:
{{skill plumb-run-tests}} says how to keep one.
{{end}}

## What good looks like

You can say, in one sentence, which process did what differently, and why
that made the test fail. The fix is there, the test passes, and its
expectation is as it was.

If the change was meant, the new behaviour is right and the test is out of
date. Say so, with the line, and change the test only then.

## Never

- Run the test again without a change to see whether it passes. On the same
  inputs a change is a finding.
- Change an expected value, a tape or a snapshot to make the test pass
  without knowing the cause.
- Add a sleep, a wait or a retry. Nothing was too slow: Plumb acts once the
  app has settled.
- Stop at the first event when it has causes.
- Take a tool error for a divergence. Plumb could not tell, so there is
  nothing to compare.
