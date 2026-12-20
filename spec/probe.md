# The probe contract

The probe is the script Plumb runs inside the app under test. In a web page
it builds the semantic tree (`probe/web/src/tree.ts`) and reports when the
page is idle (`probe/web/src/idle.ts`). This file fixes how the daemon and
the probe reach each other over WebDriver BiDi. The message shapes are in
[`protocol.schema.json`](protocol.schema.json); the names below are its
`$defs`.

## Installing: the preload function

The daemon installs each probe with `script.addPreloadScript`, so it runs
before any page script on every load.

- The script is a JavaScript function declaration, such as
  `(send) => { ... }`, not a bare script.
- It is called with exactly one argument, `send`: a BiDi channel value on
  the channel `plumb.probe` (`ProbeChannel`).
- Calling `send(message)` with a `ProbeMessage` delivers it to the daemon
  as a `script.message` event on that channel. The daemon reads it without
  a depth limit, so a message may nest as deeply as the tree does.
- A probe in a child frame shares the channel with the top-level page. A
  probe that sends something the daemon must not confuse with the page's,
  such as a tree diff, runs only in the top-level document.

## Calling: `globalThis.__plumbProbe`

Every probe in a page shares one hook object, `globalThis.__plumbProbe`
(`ProbeGlobal`):

```js
globalThis.__plumbProbe = {
  handlers: { /* command type -> (command) => reply */ },
  call(command) { /* dispatches on command.type */ },
  version: 0, // only while a tree probe is installed
};
```

- A probe creates the object if it is missing and adds its own handlers to
  `handlers`. It never replaces the object or another probe's handlers.
- `version`, when the tree probe is installed, is the version of the
  latest tree it built or diffed to. Other probes, such as the idle probe,
  read it to report `idle` at the right version. Only the tree probe
  writes it.
- `call(command)` takes a `ProbeCommand`, looks up
  `handlers[command.type]` and returns what the handler returns. It throws
  when there is no handler for that type.
- The daemon calls it with `script.callFunction`, passing the command as
  JSON text and awaiting the result, so a handler may return a value or a
  promise of one.
- The reply must survive `JSON.stringify`. `undefined` is read as `null`.
  Each command has one reply shape:

  | Command | Reply |
  | --- | --- |
  | `snapshot` | `ProbeSnapshot`: `{ version, root }` |
  | `hitTest` | `ProbeHitTest`: a node id, or `null` |
  | `register` | `null` |

- A missing hook, a missing handler, a thrown error or a rejected promise
  is a tool error, never a pass or a fail.

## Busy reasons

A `busy` message lists why the page is not settled. Most reasons are free
text for people to read, such as `fetch GET /api/cart`. Two have a fixed
meaning (`ProbeBusyReason`), and the daemon's settling depends on them:

- `load`: the probe is fresh and its page has not fired `load`. A fresh
  probe sends `busy` with `load` at once, even on a page that has already
  loaded, so the daemon can tell the new page's signals from the old
  page's.
- `input`: the probe has seen an input that the page has not finished
  handling. It is sent at once, before the page's own handlers run.

## Changing it

The channel name and the global's name are fixed. Adding a command means
adding a `ProbeCommand` variant and its reply shape here and in the schema,
in a contract pull request.
