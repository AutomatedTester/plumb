// The components a test can mount alone: the [components] table of
// plumb.toml, mirroring spec/components.schema.json. See
// spec/components.md.

/** One component that component.mount can mount alone in a harness page. */
export interface Component {
  /** The file that exports it, relative to plumb.toml. */
  module: string;
  /** The export's name; default when absent. */
  export?: string;
  /** A module whose mount(root, component, props) mounts it. */
  harness: string;
  /** Stylesheets the harness page loads before mounting. */
  css?: string[];
  /** The test files that mount it; they run, and rerun, as the component's node. */
  tests?: string[];
}

/** The [components] table, as it sits in plumb.toml. */
export interface ComponentsConfig {
  components?: Record<string, Component>;
}

/** What a harness module exports: how a project's components are mounted. */
export interface Harness {
  mount(root: HTMLElement, component: unknown, props: Record<string, unknown>): void | Promise<void>;
  unmount?(root: HTMLElement): void | Promise<void>;
}
