// What the service asks of other machines (spec/services.md, "Requests to
// the outside"). Spul answers for them at an HTTP proxy, and variables tell
// Node.js's own clients of it. Clients that are given their own agent, or
// their own list of whom to trust, do not heed those, and Node.js before
// 22.21 has no client that does. So here every TLS connection to another
// machine is made in a tunnel through the proxy, as is every connection of
// an `http` agent, and Spul's certificate is trusted wherever a list is
// given. Any other connection to another machine is refused, and Spul told.

import http from "node:http";
import net from "node:net";
import { readFileSync } from "node:fs";
import { Duplex } from "node:stream";
import tls from "node:tls";
import { fileURLToPath } from "node:url";
import workerThreads, { type WorkerOptions } from "node:worker_threads";

/** How the service reaches other machines, from its variables. */
export interface Outside {
  proxy: { host: string; port: number };
  /** Spul's certificate, as PEM. */
  certificate: string | undefined;
}

/** Tells Spul of a connection that was refused. */
export type Blocked = (host: string, port: number) => void;

/** `undefined` in an open world, where nothing is refused, and where nothing answers for other machines. */
export function outsideOf(env: NodeJS.ProcessEnv): Outside | undefined {
  if (env.SPUL_OUTSIDE === "open" || !env.HTTPS_PROXY) return undefined;
  const url = new URL(env.HTTPS_PROXY);
  let certificate: string | undefined;
  try {
    // Spul's is the first in its file.
    const all = readFileSync(env.NODE_EXTRA_CA_CERTS ?? "", "utf8");
    certificate = /-----BEGIN CERTIFICATE-----[^-]+-----END CERTIFICATE-----/.exec(all)?.[0];
  } catch {
    // Node.js itself warns of a file it cannot read.
  }
  return { proxy: { host: url.hostname, port: Number(url.port) }, certificate };
}

/** Whether a host is this machine, whose services Spul knows by other means. */
export function isHere(host: string): boolean {
  const name = host.toLowerCase().replace(/^\[|\]$/g, "").replace(/^::ffff:(?=\d+\.)/, "");
  return name === "localhost" || name.endsWith(".localhost") || name === "::1" || name === "::" || name === "0.0.0.0" || (net.isIPv4(name) && name.startsWith("127."));
}

/** TLS services that speak first, so no request in a tunnel would ever name one: mail, and file transfer. */
const SPEAKS_FIRST = new Set([465, 990, 993, 995]);

type Opened = (error: Error | null, socket?: net.Socket) => void;

/** Asks the proxy for a tunnel. The socket it gives is at the start of what the host says. */
function openTunnel(outside: Outside, host: string, port: number, done: Opened): net.Socket {
  const to = `${net.isIPv6(host) ? `[${host}]` : host}:${port}`;
  const socket = net.connect(outside.proxy);
  let head = Buffer.alloc(0);
  const settle = (error: Error | null) => {
    socket.off("data", onData).off("error", settle).off("close", onClose);
    if (error) socket.destroy();
    done(error, error ? undefined : socket);
  };
  const onClose = () => settle(new Error(`Spul's proxy closed the connection to ${to}`));
  const onData = (chunk: Buffer) => {
    head = Buffer.concat([head, chunk]);
    const end = head.indexOf("\r\n\r\n");
    if (end < 0) return;
    const status = head.subarray(0, head.indexOf("\r\n")).toString("latin1");
    socket.pause();
    const rest = head.subarray(end + 4);
    if (rest.length) socket.unshift(rest);
    settle(/^HTTP\/1\.[01] 200\b/.test(status) ? null : new Error(`Spul's proxy answered ${status} for ${to}`));
  };
  socket.on("data", onData).on("error", settle).on("close", onClose);
  socket.write(`CONNECT ${to} HTTP/1.1\r\nHost: ${to}\r\n\r\n`);
  return socket;
}

/** A tunnel that can be written to before it is open, as what TLS runs over. */
class Tunnel extends Duplex {
  #raw: net.Socket;
  #open: net.Socket | undefined;
  #waiting: ((socket: net.Socket) => void) | undefined;

  constructor(outside: Outside, host: string, port: number) {
    super();
    this.#raw = openTunnel(outside, host, port, (error, socket) => {
      if (error || !socket) return void this.destroy(error ?? undefined);
      this.#open = socket;
      socket.on("data", (chunk) => {
        if (!this.push(chunk)) socket.pause();
      });
      socket.on("end", () => this.push(null));
      socket.on("error", (e) => this.destroy(e));
      socket.on("close", () => this.destroy());
      this.#waiting?.(socket);
      socket.resume();
    });
  }

  #with(what: (socket: net.Socket) => void): void {
    if (this.#open) what(this.#open);
    else this.#waiting = what;
  }

  override _read(): void {
    this.#open?.resume();
  }
  override _write(chunk: Buffer, _encoding: BufferEncoding, done: (error?: Error | null) => void): void {
    this.#with((socket) => socket.write(chunk, done));
  }
  override _final(done: (error?: Error | null) => void): void {
    this.#with((socket) => socket.end(() => done()));
  }
  override _destroy(error: Error | null, done: (error?: Error | null) => void): void {
    this.#raw.destroy();
    done(error);
  }
  ref(): this {
    this.#raw.ref();
    return this;
  }
  unref(): this {
    this.#raw.unref();
    return this;
  }
}

/** `ca` as an option of TLS, with Spul's certificate in it. With none given, Node.js trusts the file its variable names. */
function trusting<T extends tls.SecureContextOptions>(options: T, certificate: string | undefined): T {
  if (!certificate || !options.ca) return options;
  const given = Array.isArray(options.ca) ? options.ca : [options.ca];
  return given.includes(certificate) ? options : { ...options, ca: [...given, certificate] };
}

type Listener = () => void;

/** Sends every client's requests through the proxy, and refuses the other connections. */
export function installOutside(outside: Outside, blocked: Blocked): void {
  const { certificate } = outside;
  installWorkers();

  const createSecureContext = tls.createSecureContext;
  tls.createSecureContext = (options) => createSecureContext(options && trusting(options, certificate));

  const connectTls = tls.connect as (options: tls.ConnectionOptions, listener?: Listener) => tls.TLSSocket;
  tls.connect = function (...args: unknown[]): tls.TLSSocket {
    const listener = args.findLast((arg) => typeof arg === "function") as Listener | undefined;
    const given = args.find((arg) => arg !== null && typeof arg === "object") as tls.ConnectionOptions | undefined;
    const options = trusting({ ...given }, certificate);
    if (typeof args[0] !== "object") options.port = Number(args[0]);
    if (typeof args[1] === "string") options.host = args[1];
    const host = options.host ?? "localhost";
    const port = Number(options.port);
    if (!options.socket && !options.path && !isHere(host) && !SPEAKS_FIRST.has(port)) {
      options.socket = new Tunnel(outside, host, port) as unknown as net.Socket;
    }
    return connectTls(options, listener);
  } as typeof tls.connect;

  type Create = (this: http.Agent, options: net.NetConnectOpts & { proxyEnv?: unknown }, done: Opened) => unknown;
  const agent = http.Agent.prototype as unknown as { createConnection: Create };
  const createConnection = agent.createConnection;
  agent.createConnection = function (options, done) {
    const { host = "localhost", port } = options as net.TcpNetConnectOpts;
    const path = (options as { path?: string | null; socketPath?: string }).socketPath;
    // One that has the variables asks the proxy itself.
    const itself = (this as unknown as { options?: { proxyEnv?: unknown } }).options?.proxyEnv;
    if (itself || path || typeof done !== "function" || isHere(host)) return createConnection.call(this, options, done);
    openTunnel(outside, host, Number(port), (error, socket) => {
      done(error, socket);
      // The request listens from the next tick.
      process.nextTick(() => socket?.resume());
    });
    return undefined;
  };

  const connect = net.Socket.prototype.connect as (...args: unknown[]) => net.Socket;
  net.Socket.prototype.connect = function (this: net.Socket, ...args: unknown[]): net.Socket {
    const to = destination(args);
    if (!to || isHere(to.host)) return connect.apply(this, args);
    blocked(to.host, to.port);
    const { host, port } = to;
    const message = `Spul refused a connection to ${host}:${port}: a test reaches other machines only by HTTP, which its world answers`;
    const error = Object.assign(new Error(message), { code: "ECONNREFUSED", syscall: "connect", address: host, port });
    // What is written meanwhile waits, as for any connection being made.
    (this as { connecting: boolean }).connecting = true;
    process.nextTick(() => {
      (this as { connecting: boolean }).connecting = false;
      this.destroy(error);
    });
    return this;
  } as typeof net.Socket.prototype.connect;
}

/**
 * Node.js loads the probe into a worker thread that runs a file, but not
 * into one that runs text it is given. That one is told to load what
 * covers it, which it can from Node.js 22.12, where `require` takes a module.
 */
function installWorkers(): void {
  const Worker = workerThreads.Worker;
  const file = fileURLToPath(new URL("./worker.js", import.meta.url));
  if (!(process.features as { require_module?: boolean }).require_module) return;
  workerThreads.Worker = class extends Worker {
    constructor(filename: string | URL, options?: WorkerOptions) {
      const execArgv = options?.eval ? { execArgv: [...(options.execArgv ?? process.execArgv), "--require", file] } : {};
      super(filename, { ...options, ...execArgv });
    }
  };
}

/** Where a socket is told to connect, or `undefined` for a path on this machine. */
function destination(args: unknown[]): { host: string; port: number } | undefined {
  // `net.connect` has read them already, into a list with the options first.
  const first = Array.isArray(args[0]) ? args[0][0] : args[0];
  if (first !== null && typeof first === "object") {
    const { host, port, path } = first as { host?: string; port?: unknown; path?: string | null };
    if (path || port === undefined) return undefined;
    return { host: host || "localhost", port: Number(port) };
  }
  // A path is the only text that is not a number.
  if (first === undefined || !Number.isInteger(Number(first))) return undefined;
  return { host: typeof args[1] === "string" && args[1] ? args[1] : "localhost", port: Number(first) };
}

const CHANNEL = "spul: refused connections";

/** In a worker thread, which has no connection to Spul: the main thread's probe tells it. */
export function tellMain(): Blocked {
  const channel = new BroadcastChannel(CHANNEL);
  (channel as unknown as { unref(): void }).unref();
  return (host, port) => channel.postMessage({ host, port });
}

/** Passes on to `blocked` what the worker threads refused. */
export function hearWorkers(blocked: Blocked): void {
  const channel = new BroadcastChannel(CHANNEL);
  channel.onmessage = (event) => {
    const { host, port } = (event as unknown as { data: { host: string; port: number } }).data;
    blocked(host, port);
  };
  (channel as unknown as { unref(): void }).unref();
}
