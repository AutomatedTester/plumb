# Components

A component test mounts one component alone, with given props, in a real
browser, and drives it like any page: by role and name, with its fetches
taped, its timers on the virtual clock, and a timeline with first
divergence. The shapes are in
[`components.schema.json`](components.schema.json) and
[`protocol.schema.json`](protocol.schema.json).

## The `[components]` table

Each component a test can mount is named in `plumb.toml`:

```toml
[components.outcome-badge]
module = "liveview/src/badge.ts"
export = "OutcomeBadge"
harness = "liveview/test/harness.ts"
css = ["liveview/src/style.css"]
tests = ["liveview/test/badge.component.ts"]
```

| Key | Meaning |
| --- | --- |
| `module` | The file that exports the component, relative to `plumb.toml`. |
| `export` | The export's name; `default` when absent. |
| `harness` | A module that mounts components of this kind (below). |
| `css` | Stylesheets the harness page loads before mounting. |
| `tests` | The test files that mount this component, relative to `plumb.toml`. They run, and rerun, as this component's node. |

## The harness

Plumb knows no framework. A harness module, written once per project,
says how to mount one of its components:

```ts
export function mount(root: HTMLElement, component: unknown, props: Record<string, unknown>): void | Promise<void>;
export function unmount(root: HTMLElement): void | Promise<void>; // optional
```

`client/ts` exports this shape as `Harness`.

The build graph gains a node for each component, `component:<name>`,
which builds its harness page and runs its `tests`. Plumb's
build driver compiles the component's module, the harness and everything
they import for the browser, as ES modules: TypeScript as the package's
`tsconfig.json` says, with bare imports (`react`), JSX and CSS imports
where the build supports them, and the `css` files loaded first. An import
the build cannot serve fails the build, naming it, and the mount fails
with `tool_error`. The node's hash covers the
module, the harness, the css, the tests, everything they import and the
tests' tapes, so an
unchanged component skips its tests, as any unchanged node does, and a
change reruns only the tests of the components it reaches.

## Mounting

`component.mount` (`ComponentMountParams`) mounts a component in a browser
session. The first mount opens the component's harness page at
`/__plumb/components/<name>` on the origin the world serves the app from,
so the component's relative fetches meet the app's fixtures and its test's
tape ([world.md](world.md), "Tapes"); the
reply gives the URL. That origin is the one of the session's first
`app.open`, or `http://components.test`, which nothing serves: a test
whose tape is recorded from a real server opens the app there first. A later mount in the same session unmounts what is
there (the harness's `unmount`, or Plumb empties the root when it has
none) and mounts again with the new props. When the harness page was
rebuilt since the last mount, as after a save under `plumb watch`, Plumb
reloads the page first, so the changed code runs. `props` must survive
JSON; callback props cannot be passed yet.

Plumb records each mount on the action stream before the harness runs it
(`ComponentMountedBody`, with the next action id as its `cause`), then
answers once the page has settled, as `act.perform` does. Replay,
`session.fork` and `session.promote` treat it as an action; promotion
writes it as `session.mount(name, props)`, which is also how the client
calls it.

| When | The call fails with |
| --- | --- |
| The component is not in the table | `not_found`, whose `choices` list those that are |
| The harness page fails to build | `tool_error` |
| The harness's `mount` throws or rejects | `not_actionable`, the app's failure, with the error on the log stream |
| The session is browserless | `invalid_params` |

## Changing it

The table, the harness shape and the method change together in a contract
pull request, with the schema, the Rust types in `crates/plumb-protocol`
and the TypeScript types in `client/ts`.
