<!-- Spul writes this block and edits inside it are replaced. Put your own rules outside it. -->
## Testing with Spul

This project builds and tests with Spul.

- Run tests with `{{call test.run {"selection": "affected"}}}`, never with the
  test runner itself. Build with `{{call build.run}}`.
- Find elements by role and accessible name only: no CSS selectors, XPath or
  test ids.
- Never add a sleep, a wait, a retry or polling to a test. Spul answers once
  the app has settled.
- A test that fails is not run again to see if it passes. Its first
  divergence is the bug report: `{{tool timeline.diverge}}`.
- `{{value ErrorKind tool_error}}`, `{{value ErrorKind not_implemented}}`,
  `{{value ErrorKind not_idle}}` and `{{value ErrorKind capability_denied}}`
  mean that Spul could not tell. Report them as that, never as a pass or a
  fail.
- Do not raise a session's capabilities, record tapes or accept one unless a
  person asked.

Spul's skills, whose names start with `spul-`, say how to do each job. Read
the one that fits before you start.
