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
```

| Key | Meaning |
| --- | --- |
| `module` | The file that exports the component, relative to `plumb.toml`. |
| `export` | The export's name; `default` when absent. |
| `harness` | A module that mounts components of this kind (below). |
| `css` | Stylesheets the harness page loads before mounting. |

## The harness

Plumb knows no framework. A harness module, written once per project,
says how to mount one of its components:

```ts
export function mount(root: HTMLElement, component: unknown, props: Record<string, unknown>): void | Promise<void>;
export function unmount(root: HTMLElement): void | Promise<void>; // optional
```

`client/ts` exports this shape as `Harness`. The build graph gains a node
for each component's harness page: a small page that loads the css,
imports the harness and the component, and waits for Plumb to mount. Its
hash covers the module, the harness, the css and everything they import,
so an unchanged component skips its tests, as any unchanged node does.

## Mounting

`component.mount` (`ComponentMountParams`) mounts a component in a browser
session. The first mount opens the component's harness page in the
session's world, at a URL Plumb serves; the reply gives it. A later mount
in the same session calls the harness's `unmount`, when it has one, and
mounts again with the new props, which is how `plumb watch` remounts a
changed component without opening a new page. `props` must survive JSON.

Plumb records each mount on the action stream before the harness runs it
(`ComponentMountedBody`, with the next action id as its `cause`), then
answers once the page has settled, as `act.perform` does. Replay,
`session.fork` and `session.promote` treat it as an action; promotion
writes it as `session.mount(name, props)`. The client calls it as
`session.mount(...)`.

A component that is not in the table fails with `not_found`, whose
`choices` list the components that are. A browserless session fails with
`invalid_params`.

## Changing it

The table, the harness shape and the method change together in a contract
pull request, with the schema, the Rust types in `crates/plumb-protocol`
and the TypeScript types in `client/ts`.
