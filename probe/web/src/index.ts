// The in-page probe. W4 adds the semantic tree builder and W5 the idle
// signal; both talk to the daemon over one BiDi script.message channel.

/** The BiDi channel name the probe and the daemon share. */
export const CHANNEL = "plumb.probe";
