---
name: plumb-run-tests
description: Builds and tests a project through Plumb and reads the outcome. Use whenever you would run a build or any test in a repository that uses Plumb, and when Plumb answers with a tool error.
---
# Run tests through Plumb

Plumb runs the project's own test scripts, and only the ones your change
reaches. It gives the same run for the same inputs, so every result means
something: read all of them, and never run a test again to see if it changes
its mind.

## Steps

1. **Build what you changed.** {{call build.run}} builds everything. Name
   what you changed in `{{param build.run targets}}` to build only that. When
   one of `{{field build.run items}}` did not pass, fix that first: its
   `{{field build.run items.reason}}` has the compiler's error.
2. **Run the tests your change reaches.**
   {{call test.run {"selection": "affected"}}}. It leaves out what has not
   changed since it last passed. `{{param test.run filter}}` keeps the
   targets whose id contains a text, such as a package's name; it does not
   look at the names of tests.
3. **Read what was cut.** A long reply, or one over
   `{{param test.run max_bytes}}`, ends early: while there are
   `{{field test.run handles}}`, read each with
   {{call handle.read {"handle": "<handle>"}}}. A failed test may be in there.
4. **Sort every item.** Use its `{{field test.run items.outcome}}` and
   `{{field test.run items.reason}}`, as the table below says. Do not go by
   `{{field test.run outcome}}` alone: it can be a pass while a test could not
   run.
5. **Find each failure's cause.** Use {{skill plumb-read-divergence}} before
   you change any code. A test that passed with a reason needs it too.
6. **Clear what kept a test from running.** For each item that Plumb could
   not tell, its reason names what is missing, such as a service that did not
   start or a browser that is not installed. Put that right if it is yours to
   change. If not, report it.
7. **Run them again after the change.**
   {{call test.run {"selection": "affected"}}} runs what did not pass, and
   what your change reached. Sort every item again.

## What an item means

| Outcome | Reason | It means |
| --- | --- | --- |
| `{{value test.run items.outcome pass}}` | none | It passed. |
| `{{value test.run items.outcome pass}}` | starts with "undeclared nondeterminism" | It passed, but did something else than last time on the same inputs. That is a finding. |
| `{{value test.run items.outcome fail}}` | what failed, then the first divergence | The app or the test is wrong. |
| `{{value test.run items.outcome skipped}}` | "unchanged at ..., passed last run" | It passed before, and nothing it depends on has changed. |
| `{{value test.run items.outcome skipped}}` | starts with "blocked" | Something it depends on failed. Fix that, and it runs. |
| `{{value test.run items.outcome skipped}}` | starts with "tool_error" | Plumb could not tell. Not a pass, and not a fail. |
| `{{value test.run items.outcome skipped}}` | anything else, or none | The test skipped itself, so it checked nothing. |
| `{{value test.run items.outcome tool_error}}` | what went wrong | Plumb could not tell. Not a pass, and not a fail. |

## When Plumb answers with an error

An error is not a result either. Its `{{field Error data.kind}}` says what
kind it is, and each of `{{field Error data.next}}` is a call that would
work, with why. Try those first. `{{field Error data.choices}}` lists the
names that exist when yours did not.

`{{value ErrorKind capability_denied}}` means that a person has not allowed
the session to do that. Report it. Do not look for a way around it.

{{only cli}}
## Calls that belong together

Without `--daemon`, each command runs a daemon of its own and stops it, and
what was open there is gone. That is fine for tests and for reading runs,
which are kept on disk. A session lives in one daemon, so to use one, start
{{command up --listen 127.0.0.1:0}} in the background first. It prints the
address it listens on. Give that to each command as `--daemon <address>`, and
stop it when you are done.

A command exits with 0 for a pass, 1 for a fail, 2 for a call that was wrong
and 3 when Plumb could not tell.
{{end}}

## What to report

Say how many passed, name each test that failed with its cause, and name each
one that Plumb could not tell with its reason. "All tests pass" is true only
when nothing is left in the last two.

## Never

- Run a failed test again without a change, to see whether it passes.
- Add a sleep, a wait, a retry or polling. Plumb answers once the app has
  settled.
- Find an element by CSS selector, XPath or test id. Use its role and name.
- Run the test runner itself, such as `npm test` or `pytest`: its runs have
  no baseline to compare with.
- Count a tool error as a pass or a fail, or skip a test to get rid of one.
