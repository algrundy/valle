# gumpla-capture

Capture sink for Gumpla.

Current shape:

```text
gomitm length-prefixed JSON frames
    ↓
gumpla-capture TCP server
    ↓
DashMap flow assembly
    ↓
CompletedFlow fanout
    ├─ rolling WARC writer
    └─ record/extractor sink placeholder
```

Important decisions:

- No local spool orchestration.
- No global `Arc<Mutex<Manager>>`.
- No shard actor layer for now.
- Frames are kept because they make gomitm integration/generalization easy.
- Flows are assembled with `DashMap` keyed by `session_id:flow_id`.
- Completed flows are appended to a rolling WARC writer.
- WARC roll happens only after a flow is written.
- `MAX_WARC_BYTES` defaults to ~80 MiB.

This keeps capture simple: write evidence first, then Gumpla indexing can crack
open completed WARCs for extraction/search/facts.
