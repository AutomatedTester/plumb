// The services behind a client: the [services], [slices] and [databases]
// tables of plumb.toml, mirroring spec/services.schema.json. See
// spec/services.md.

/** Work a service does on a schedule. Settling never waits for it. */
export interface PeriodicWork {
  name: string;
  every_ms: number;
}

interface ServiceFields {
  /** The program and its arguments, run without a shell in dir. */
  start: string[];
  /** Relative to plumb.toml; its directory when absent. */
  dir?: string;
  /** The port it listens on; Plumb also sets PORT. */
  port: number;
  /** A path Plumb polls with GET until it answers 2xx; without it, ready once the port accepts connections. */
  ready?: string;
  env?: Record<string, string>;
  /** A key of ServicesConfig.databases; Plumb sets DATABASE_URL. */
  database?: string;
  periodic?: PeriodicWork[];
}

/** One service. runtime other has no probe, so probe cannot be true there. */
export type Service = ServiceFields &
  ({ runtime: "node" | "python"; probe?: boolean } | { runtime: "other"; probe?: false });

/** Services that run for real in a test. Calls to any other service are answered by the world. */
export interface Slice {
  services: string[];
}

/** A database Plumb runs: migrations is a directory of files applied in name order. */
export interface Database {
  engine: "postgres";
  migrations: string;
  /** The function that fills it after the migrations: a module path relative to plumb.toml, optionally #name. */
  seed?: string;
}

/** The three tables, as they sit side by side in plumb.toml. */
export interface ServicesConfig {
  services?: Record<string, Service>;
  slices?: Record<string, Slice>;
  databases?: Record<string, Database>;
}

/** Whether Plumb loads a probe into the service: never for runtime other, otherwise unless probe is false. */
export function hasProbe(service: Service): boolean {
  return service.runtime !== "other" && service.probe !== false;
}
