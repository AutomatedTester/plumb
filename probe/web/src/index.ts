// The in-page probe: the semantic tree builder and the idle signal;
// both talk to the daemon over one BiDi script.message channel.

/** The BiDi channel name the probe and the daemon share. */
export const CHANNEL = "plumb.probe";
