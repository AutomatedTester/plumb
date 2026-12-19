// The idle signal (workstream W5). Not implemented yet.

export type IdleMessage =
  | { type: "busy"; reasons: string[] }
  | { type: "idle"; version: number };

export class IdleTracker {
  constructor(
    _send: (m: IdleMessage) => void,
    _version: () => number,
    _defer: (cb: () => void) => void,
  ) {}
  get idle(): boolean {
    throw new Error("idle tracker is not implemented yet");
  }
  begin(_reason: string): () => void {
    throw new Error("idle tracker is not implemented yet");
  }
  input(): void {
    throw new Error("idle tracker is not implemented yet");
  }
  register(_work: string, _periodic: boolean): () => void {
    throw new Error("idle tracker is not implemented yet");
  }
}

export function installIdle(_win: Window, _tracker: IdleTracker): void {
  throw new Error("idle instrumentation is not implemented yet");
}
