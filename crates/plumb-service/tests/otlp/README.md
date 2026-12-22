Bodies that real OpenTelemetry exporters sent, kept as they arrived, for
`tests/otlp.rs`. Each holds a server span under `traceparent`
`00-e57fce2c132181f13b920beb08962d01-4c379aa17da9771c-01` and a span under it.

| File | Exporter |
| --- | --- |
| `python.bin` | `opentelemetry-exporter-otlp-proto-http` 1.46.2: protobuf |
| `node.json`, `node.json.gz` | `@opentelemetry/exporter-trace-otlp-http` 0.303.0, plain and with `OTEL_EXPORTER_OTLP_COMPRESSION=gzip` |
| `node.bin.gz` | `@opentelemetry/exporter-trace-otlp-proto` 0.303.0, protobuf with gzip |
