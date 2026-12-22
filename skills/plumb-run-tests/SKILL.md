---
name: plumb-run-tests
description: Builds and tests a project through Plumb and reads the outcome. Use whenever you would run a build or any test in a repository that uses Plumb, and when Plumb answers with a tool error.
---
# Run tests through Plumb

1. Build first: {{call build.run}}. Stop if `{{field build.run outcome}}` is
   not `{{value build.run outcome pass}}`, and fix the build.
2. Run what your change reaches:
   {{call test.run {"selection": "affected"}}}. Narrow it with
   `{{param test.run filter}}`, text that is in the tests' names.
3. Read `{{field test.run outcome}}`, then each of `{{field test.run items}}`
   that did not pass. When `{{field test.run handles}}` is not empty the reply
   was cut: read each with `{{tool handle.read}}`.

## What an outcome means

- `{{value test.run outcome pass}}`: the tests your change reaches passed. A
  test that was skipped has not changed since it last passed.
- `{{value test.run outcome fail}}`: the app or the test is wrong. Find the
  cause before you change anything.
- `{{value test.run outcome tool_error}}`: Plumb could not tell. It is
  neither a pass nor a fail. Read the reason, fix the setup or report it, and
  never say that the tests passed or failed.

An error's `{{field Error data.next}}` lists calls that would work, each with
why. Try those before anything else.

## Never

- Run a failed test again to see whether it passes. The same inputs give the
  same run, so a change is a finding.
- Add a sleep, a wait or a retry. Plumb answers once the app has settled.
- Find an element by CSS selector, XPath or test id. Use its role and name.
