# gumshoe-mitm MVP

Small go-mitmproxy wrapper that emits Gumshoe `CaptureFrame` messages to capture-core.

Protocol:

```text
uint32 big-endian JSON length
CaptureFrame JSON
```

Run locally:

```bash
go mod tidy
go run ./cmd/gumshoe-mitm
```

Useful env:

```text
MITM_ADDR=:9080
CAPTURE_CORE_ADDR=127.0.0.1:7879
BLOCKLIST_PATH=./blocklist.txt
MITM_CERT_PATH=./certs
MITM_SSL_INSECURE=false
MITM_SOURCE=go-mitmproxy
```

Notes:

- The frame types are local to this module in `internal/mitm/frame.go`.
- Do not import `capture-core/internal/...` from this binary. That creates an internal package boundary mess and couples the intake adapter to capture-core implementation details.
- `go.sum` may contain extra old entries. `go mod tidy` will clean them once dependencies are available.
