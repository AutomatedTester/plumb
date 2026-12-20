// The world a test runs in: the [world] table of plumb.toml and the tape
// file format, mirroring spec/world.schema.json. See spec/world.md.

/** A request's method (any case) and a URL glob, where * matches any run of characters. */
export interface RequestMatch {
  method?: string;
  url: string;
}

/** At most one of body, json and file. file is relative to the directory of plumb.toml. */
export type FixtureResponse = {
  status?: number;
  headers?: Record<string, string>;
} & ({ body?: string; json?: never; file?: never } | { json: unknown; body?: never; file?: never } | { file: string; body?: never; json?: never });

export interface Fixture {
  match: RequestMatch;
  response: FixtureResponse;
}

export interface TapesDecl {
  /** Defaults to "tapes". */
  dir?: string;
}

export interface ClockDecl {
  /** "virtual" by default. */
  mode?: "virtual" | "real";
  /** RFC 3339; defaults to 2000-01-01T00:00:00Z. */
  start?: string;
}

export interface Viewport {
  width: number;
  height: number;
  device_pixel_ratio?: number;
}

export interface Device {
  locale?: string;
  timezone?: string;
  viewport?: Viewport;
}

export interface SnapshotDecl {
  /** A module path relative to plumb.toml, optionally #export. */
  setup: string;
}

/** The fields a per-test override may change. */
export interface WorldSettings {
  fixtures?: Record<string, Fixture>;
  tapes?: TapesDecl;
  /** Host patterns, such as localhost:* or *.example.com. */
  pass_through?: string[];
  polls?: RequestMatch[];
  clock?: ClockDecl;
  seed?: number;
  device?: Device;
  /** The snapshot each test starts from: a key of World.snapshots. */
  snapshot?: string;
}

/** Changes for the tests whose names match the glob in tests. */
export interface WorldOverride extends WorldSettings {
  tests: string;
}

/** The [world] table of plumb.toml. Every field is optional. */
export interface World extends WorldSettings {
  /** "gated" by default. */
  network?: "gated" | "open";
  snapshots?: Record<string, SnapshotDecl>;
  /** Applied in order; a later override wins field by field, fixtures merge by name. */
  overrides?: WorldOverride[];
}

export type BodyEncoding = "utf8" | "base64";

/** By lower-case name; a header sent more than once (set-cookie) keeps each value in a list. */
export type TapeHeaders = Record<string, string | string[]>;

export interface TapeEntry {
  request: { method: string; url: string; headers?: TapeHeaders; body?: string; encoding?: BodyEncoding };
  response: { status: number; headers?: TapeHeaders; body?: string; encoding?: BodyEncoding };
}

/** One test's recorded traffic, in <package>/tapes/<suite>/<test>.json. */
export interface Tape {
  version: 1;
  test: string;
  recorded_at: string;
  entries: TapeEntry[];
}

/** The wall time a virtual clock starts at when [world] gives none. */
export const DEFAULT_CLOCK_START = "2000-01-01T00:00:00Z";

/**
 * A snapshot's inputs: the setup function's dependency hash folded with the
 * test's device, clock and seed. The same as Rust's snapshot_inputs; see
 * spec/world.md.
 */
export async function snapshotInputs(
  setupHash: string,
  world: { device?: Device; clock?: ClockDecl; seed?: number },
): Promise<string> {
  const device = world.device ?? {};
  const v = device.viewport;
  const viewport = v ? `${v.width}x${v.height}${v.device_pixel_ratio === undefined ? "" : `@${v.device_pixel_ratio}`}` : "";
  const text = [
    "plumb.snapshot-inputs.v1",
    `setup=${setupHash}`,
    `locale=${device.locale ?? ""}`,
    `timezone=${device.timezone ?? ""}`,
    `viewport=${viewport}`,
    `clock=${world.clock?.mode ?? "virtual"}@${world.clock?.start ?? DEFAULT_CLOCK_START}`,
    `seed=${world.seed ?? 0}`,
  ].join("\n");
  const digest = await globalThis.crypto.subtle.digest("SHA-256", new TextEncoder().encode(text));
  return `sha256:${Array.from(new Uint8Array(digest), (b) => b.toString(16).padStart(2, "0")).join("")}`;
}
