// A bounded reply cuts its long lists and leaves a handle for each part it
// left out (spec/agents.md, "Bounded replies"). handle.read returns a
// part, bounded the same way, so it can leave handles of its own.
import type { Caller } from "./session.ts";

/** The items behind `handles`, in order: each handle's part, then the
 * parts its read left behind. For handles that continue one list. */
export async function readAll<T>(caller: Caller, handles: readonly string[], options: { maxBytes?: number } = {}): Promise<T[]> {
  const items: T[] = [];
  for (const handle of handles) {
    const params = options.maxBytes === undefined ? { handle } : { handle, max_bytes: options.maxBytes };
    const { value, handles: more } = await caller.call("handle.read", params);
    if (!Array.isArray(value)) throw new Error(`the handle ${handle} reads back ${typeof value}, not a list`);
    items.push(...(value as T[]));
    items.push(...(await readAll<T>(caller, more, options)));
  }
  return items;
}
