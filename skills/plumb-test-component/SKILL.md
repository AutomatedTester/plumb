---
name: plumb-test-component
description: Write a test that mounts one UI component alone in a real browser with Plumb and drives it by role and name. Use when a change adds or touches one component.
---

# Test a component

A component test mounts one component with the props you give it, in a real
browser, with no app around it. It is the cheapest test that still clicks and
renders for real. Use it for what the component does by itself. For what the
page around it does, test the page.

{{only cli}}
A session lives in a daemon, and a command without `--daemon` starts one that
ends with it. So first run `{{command up}}` in the background, and add
`--daemon ws://127.0.0.1:7777` to every command below.

{{end}}
## Steps

1. **Declare it.** Skip this if `plumb.toml` already names the component under
   `[components]`. Otherwise add it, with paths relative to `plumb.toml`:

   ```toml
   [components.quantity]
   module = "web/src/quantity.ts"       # the file that exports it
   export = "Quantity"                  # leave out for the default export
   harness = "web/test/harness.ts"      # how to mount this project's components
   css = ["web/src/style.css"]          # optional

   [build.targets."component:quantity"]
   world = true                         # its fetches meet [world]'s fixtures
   ```

   The harness is one module for the whole project. Use the one the other
   components name. If there is none, write it, calling your framework's own
   render function:

   ```ts
   export function mount(root: HTMLElement, component: unknown, props: Record<string, unknown>): void {
     root.append((component as (props: Record<string, unknown>) => HTMLElement)(props));
   }
   ```

   A component that imports packages, JSX or CSS needs `esbuild` installed at
   the root of the repository.

2. **Mount it.** Start a session, mount the component with props that put it in
   the state the change is about, and read what is there:

   ```sh
   {{call session.new}}
   {{call component.mount {"session": "<session>", "component": "quantity", "props": {"name": "Enamel mug", "value": 1, "max": 2}}}}
   {{call tree.get {"session": "<session>"}}}
   ```

   If mounting fails, the error's `{{field Error data.kind}}` says whose
   failure it is:

   - `{{value ErrorKind not_found}}`: the name is not in `[components]`.
     `{{field Error data.choices}}` lists those that are.
   - `{{value ErrorKind tool_error}}`: the page did not build. The message
     names the import or file. Fix that. It says nothing about the component.
   - `{{value ErrorKind not_actionable}}`: the component threw. That is a bug
     in it, or props it cannot take.

3. **Drive it.** Act by role and name, and assert what the component is for:

   ```sh
   {{call act.perform {"session": "<session>", "intent": "tap", "locator": {"role": "button", "name": "One more"}}}}
   {{call assert.state {"session": "<session>", "locator": {"role": "button", "name": "One more"}, "expect": {"enabled": false}}}}
   ```

   For another state, `{{tool component.mount}}` again in the same session with
   other props: the component starts afresh. If an element has no role or name
   to find it by, a person using a screen reader cannot find it either: fix the
   component.
   End the session when you know the steps:

   ```sh
   {{call session.end {"session": "<session>"}}}
   ```

4. **Write the test.** Write the same steps in a file of its own, one test for
   each thing the component does:

   ```ts
   // @live plumb-daemon: mounts the component in a real browser.
   import { expect, promoted } from "@plumb/client";

   const title = "stops at the most the shop has";
   promoted(title, async (session) => {
     await session.mount("quantity", { name: "Enamel mug", value: 1, max: 2 });
     await session.app.button("One more").tap();
     await expect(session.app.status("2 Enamel mug")).toBeVisible();
     await expect(session.app.button("One more")).toBeDisabled();
   }, { test: `component:quantity::${title}` });
   ```

   Then list the file in the component's table, or Plumb never runs it:

   ```toml
   tests = ["web/test/quantity.component.ts"]
   ```

   Keep the `component:<name>::<title>` form: it ties the run to this
   component, so that a later failure has a baseline. If the project already
   has a helper for component tests, use that. Do not use
   `{{tool session.promote}}` here: it writes tests for a package's suite, not
   for a component.

5. **Run it.** Only this component's tests run, and they are skipped while
   nothing they use has changed:

   ```sh
   {{call test.run {"selection": "affected", "filter": "component:quantity"}}}
   ```

   Every test you wrote must be in `{{field test.run items}}` with the outcome
   `{{value test.run items.outcome pass}}`. One that is missing is not listed in
   `tests`. One that is skipped with a tool error as its reason has not run.

6. **See it fail.** Break what the test is about in the component, such as its
   limit, and call `{{tool test.run}}` as in step 5. The test must be
   `{{value test.run items.outcome fail}}`. If it passes, it checks too little:
   go back to step 3. Put the code back and run it once more. It must pass.

## What a component test cannot do

- Props go over the wire as JSON, so a callback cannot be passed. Assert what
  the component shows or requests. Test what its parent does with a callback
  on the page.
- A request the component makes is answered by [world]'s fixtures and the
  test's tape, and refused if neither has it. Declare a fixture for it. For
  a session to have a test's own overrides and tape, start it with
  `{{param session.new test}}` set to the test's name.

## Never

- Never find an element by CSS, XPath or test id, and never add a sleep, a wait
  or a retry. Every call answers once the component has settled.
- Never mount it in a simulated DOM to get around a tool error. Report the
  tool error: it is neither a pass nor a fail.
- Never reach into the component's state. Assert what a person perceives.
