---
name: plumb-close-gap
description: Find what a code change leaves untested with Plumb, and turn each gap into a test that fails when the code is broken. Use after changing an app's code, before calling the change done.
---

# Close a gap

A gap is something a change added that no test checks, such as a new button
no test presses. A gap is closed when a test passes on the change and fails
once the code behind it is broken. A test that only touches the code hides
the gap instead.

{{only cli}}
A session lives in a daemon, and a command without `--daemon` starts one that
ends with it. So first run `{{command up}}` in the background, and add
`--daemon ws://127.0.0.1:7777` to every command below.

{{end}}
## Steps

1. **Run what the change reaches.** Plumb reads gaps from the runs of the code
   as it is now, so build and test it first:

   ```sh
   {{call build.run}}
   {{call test.run {"selection": "affected"}}}
   ```

   If a test fails, stop and use {{skill plumb-read-divergence}}.

2. **List the gaps.** Give the branch or commit the change started from:

   ```sh
   {{call graph.gaps {"base": "<base>"}}}
   ```

   Keep the reply's `{{field graph.gaps base}}` and each finding's
   `{{field GapFinding id}}`. If `{{field graph.gaps handles}}` is not empty,
   the lists were cut: read the rest with `{{tool handle.read}}`. Then, by list:

   - `{{value GapList run}}`: unless the line says `no failures on this code`,
     make its `{{field GapFinding next}}` call and list again.
   - `{{value GapList blocked}}`: fix the failure it names, and list again.
   - `{{value GapList unexercised}}`: take each through the steps below. A line
     that says something is not known, or cannot be told, is not a gap yet:
     make its `{{field GapFinding next}}` call, or report it if it has none.

3. **Start where it is on screen.** Make the finding's first
   `{{field GapFinding next}}` call, exactly as given. `{{tool session.fork}}`
   replays a test up to where the element shows. `{{tool session.new}}` starts
   in that test's world with nothing open: `{{tool app.open}}` the URL the test
   opens, and take its actions first with `{{tool act.perform}}`. Then look:

   ```sh
   {{call tree.get {"session": "<session>"}}}
   ```

4. **Use it as a person would.** Find it by role and name, with the element
   around it where two match:

   ```sh
   {{call act.perform {"session": "<session>", "intent": "tap", "locator": {"role": "button", "name": "Empty cart"}}}}
   ```

   The reply's `{{field act.perform diff}}` is what changed on screen.

5. **Assert what it is for.** Work out what should happen from the change's
   purpose, not from the screen, and check that:

   ```sh
   {{call assert.state {"session": "<session>", "locator": {"role": "text", "name": "Your cart is empty."}, "expect": {"visible": true}}}}
   ```

   `{{tool assert.history}}` checks that a request was sent once, or never. If
   an assertion fails:

   - its `{{field assert.state detail}}` says nothing in [world] answers a
     request: this test's tape lacks it. `{{tool session.end}}`, then
     `{{tool session.new}}` as another of the finding's
     `{{field GapFinding tests}}`, one that makes the same request. In it,
     `{{tool app.open}}` and `{{tool act.perform}}` as that test does, then use
     the element and assert again. If no test makes the request, use
     {{skill plumb-refresh-tapes}}.
   - the app is wrong: you found a bug. End the session, fix the app and go
     back to step 1. Never change the assertion to match the bug.

6. **Promote it to a test.** Name what a person would see happen, then end the
   session:

   ```sh
   {{call session.promote {"session": "<session>", "name": "emptying the cart takes every line away", "language": "typescript"}}}
   {{call session.end {"session": "<session>"}}}
   ```

   The reply's `{{field session.promote code}}` holds only the assertions that
   passed: check that yours is there. Keep the file at
   `{{field session.promote path}}` together with the one at
   `{{field session.promote tape}}`.

7. **See it fail.** Break the code the test is about: make the function do
   nothing, or return the wrong thing. Then `{{tool build.run}}` and
   `{{tool test.run}}` as in step 1. In
   `{{field test.run items}}`, the test that promoting gave you as
   `{{field session.promote test}}` must be
   `{{value test.run items.outcome fail}}`. If it passes, it does not check the
   change: put the code back, delete the test and its tape, and go back to
   step 3 for a better assertion. If you cannot edit code, say this was not
   checked.

8. **Check that the gap is gone.** Put the code back, `{{tool build.run}}` and
   `{{tool test.run}}` once more, then `{{tool graph.gaps}}` with the
   `{{param graph.gaps base}}` you kept. The new test must be
   `{{value test.run items.outcome pass}}` and the finding's id must be gone.

## Changed code no test would notice breaking

`{{value GapList unverified}}` is not in the reply unless asked for by name.
**Ask for it only when a person asked you to.** Plumb then breaks each changed
function in a copy of the repository and runs its tests, as this user and with
the daemon's environment. The files are a copy. The databases and services are
the ones the tests always use, and the check that is broken may be the one that
stops a test from deleting something. To name other services first, see
https://github.com/AutomatedTester/plumb/blob/trunk/docs/adopting.md.

```sh
{{call graph.gaps {"base": "<base>", "lists": ["unverified"]}}}
```

For each function it names, write a test of what that function is for: through
steps 3 to 6 if it shows on screen, or a unit test beside the others if not.
Then do steps 7 and 8. Where the line says it is not known whether a test
checks a function, as in a package with a promoted test, step 7 is how to tell.

## What a tape cannot show

A tape answers by a request's method and URL, and ignores its body. An app that
sends the wrong quantity still gets the right answer, so the test passes. When
the body is what changed, test it with the service running: use a test whose
[world] names a slice, or say that the gap is still open.

## Never

- Never promote a session with no assertion of what the change does.
- Never find an element by CSS, XPath or test id, and never add a sleep, a wait
  or a retry. Every call answers once the app has settled.
- Never count a tool error as a pass or a fail. If a session is refused with
  `{{value ErrorKind capability_denied}}`, report it.
- Never edit a promoted test until it passes. Start again from the finding.
