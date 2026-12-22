# Plumb

One tool for building and testing web and mobile apps, including the
services behind them. Plumb replaces each guess a test makes with a fact:
the app says when it is settled, the tool owns time, network and data, and
every run is recorded.

Goal: Plumb builds and tests Plumb.

## Layout

```
crates/plumb/            the plumb binary: daemon + CLI
crates/plumb-protocol/   protocol and timeline types, checked against spec/
crates/plumb-daemon/     JSON-RPC over WebSocket, sessions, mock server
crates/plumb-timeline/   append-only, content-addressed run timeline
crates/plumb-browser/    WebDriver BiDi driver and endpoint
crates/plumb-semantic/   semantic tree and locator resolution
crates/plumb-act/        actions, settling and assertions
crates/plumb-build/      build driver and hashed dependency graph
docs/                    guides for teams that adopt Plumb
spec/                    JSON Schemas for the protocol and the timeline
client/ts/               thin TypeScript client
probe/web/               in-page web probe
liveview/                timeline viewer (Plumb's own app under test)
e2e/                     Plumb's end-to-end tests
```

## Try it

```sh
cargo run -p plumb -- mock-server --listen 127.0.0.1:7777
```

The mock server answers every protocol method with a canned, schema-valid
reply. See [CONTRIBUTING.md](CONTRIBUTING.md) for how to build and test.

[docs/adopting.md](docs/adopting.md) says how an existing app takes up Plumb,
one rung at a time.

## License

Plumb is licensed under the [Apache License, Version 2.0](LICENSE).
