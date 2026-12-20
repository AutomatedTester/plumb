// Where the live view reads timelines from. Phase 1 reads the read-only
// timeline layout of testdata/timelines over HTTP; see that directory's README.
import { parseEvents, type DivergeResult, type Run, type TimelineEvent } from "./model.ts";

export interface TimelineSource {
  runs(): Promise<Run[]>;
  events(run: string): Promise<TimelineEvent[]>;
  /** The run's first divergence from its baseline, or undefined when none is recorded. */
  divergence(run: string): Promise<DivergeResult | undefined>;
  blobUrl(hash: string): string;
}

type Fetch = (url: string) => Promise<Response>;

export class HttpSource implements TimelineSource {
  readonly #base: string;
  readonly #fetch: Fetch;

  /** `base` is the URL of the timelines directory, ending in a slash. */
  constructor(base: string, fetchFn: Fetch = (url) => fetch(url)) {
    this.#base = base.endsWith("/") ? base : `${base}/`;
    this.#fetch = fetchFn;
  }

  /** The file's text; with `optional`, undefined when it does not exist (404). */
  async #get(path: string): Promise<string>;
  async #get(path: string, optional: true): Promise<string | undefined>;
  async #get(path: string, optional = false): Promise<string | undefined> {
    const url = this.#base + path;
    const res = await this.#fetch(url);
    if (optional && res.status === 404) return undefined;
    if (!res.ok) throw new Error(`${url}: ${res.status} ${res.statusText}`.trim());
    return res.text();
  }

  async runs(): Promise<Run[]> {
    const index = JSON.parse(await this.#get("index.json")) as { runs: string[] };
    return Promise.all(index.runs.map(async (id) => JSON.parse(await this.#get(`${encodeURIComponent(id)}/run.json`)) as Run));
  }

  async events(run: string): Promise<TimelineEvent[]> {
    return parseEvents(await this.#get(`${encodeURIComponent(run)}/events.jsonl`));
  }

  async divergence(run: string): Promise<DivergeResult | undefined> {
    const text = await this.#get(`${encodeURIComponent(run)}/diverge.json`, true);
    return text === undefined ? undefined : (JSON.parse(text) as DivergeResult);
  }

  blobUrl(hash: string): string {
    const match = /^sha256:([0-9a-f]{64})$/.exec(hash);
    if (!match) throw new Error(`${hash} is not a sha256 content hash`);
    return `${this.#base}blobs/${match[1]}`;
  }
}
