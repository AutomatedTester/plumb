// Where the live view reads timelines from. Phase 1 reads the read-only
// timeline layout of testdata/timelines over HTTP; see that directory's README.
import { parseEvents, type Run, type TimelineEvent } from "./model.ts";

export interface TimelineSource {
  runs(): Promise<Run[]>;
  events(run: string): Promise<TimelineEvent[]>;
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

  async #get(path: string): Promise<string> {
    const url = this.#base + path;
    const res = await this.#fetch(url);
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

  blobUrl(hash: string): string {
    const match = /^sha256:([0-9a-f]{64})$/.exec(hash);
    if (!match) throw new Error(`${hash} is not a sha256 content hash`);
    return `${this.#base}blobs/${match[1]}`;
  }
}
