// Writes generated/tree.js from src/tree.ts: types stripped and `export`
// dropped, leaving a plain script the daemon wraps in its preload function.
// Run with `npm run bundle -w probe/web`.

export function bundle(_source: string): string {
  throw new Error("not implemented");
}
