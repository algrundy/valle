The snoop direction is smart and principled. Pure telemetry — hashes, timing, step completion signals, system health metrics — means even if someone gets read access to snoop they learn almost nothing useful about what's being investigated. The manifest hash as the identifier rather than a human-readable investigation name is the right call. Someone looking at snoop sees:

```
manifest: sha256:a3f9c2...
step: sha256:b7d1e4...
status: complete
duration_ms: 14823
facts_emitted: 847291
```

Not "utah_law_enforcement_training, step: ingest_post_officers." The investigation content is opaque from snoop's perspective. Errors get hashed identifiers too — the error type might be useful (ClickHouse connection refused, MinIO timeout) but the content of what failed shouldn't reveal what was being investigated.

The single binary compromise concern is real — it's the classic tradeoff. Smaller attack surface from fewer moving parts, but a successful compromise gets you more. Honeypots are the right countermeasure here and counterintelligence thinking applies directly.

A few honeypot layers worth thinking through:

**Canary tokens in MinIO** — create fake WASM blobs with plausible names that nobody should ever access. `investigation_blackrock_financials_v2.wasm`, `utah_law_enforcement_classified.wasm`. If anything touches those keys you get an immediate signal. Canarytokens.org generates URL-based tokens that phone home on access, but you could also implement this natively — gumd logs any attempt to load a blob that isn't in any registered manifest.

**Fake ClickHouse tables** — a `gumpla.sensitive_findings` table that looks like it contains investigation results but is actually empty and monitored. Any SELECT against it triggers a snoop alert. Someone who got ClickHouse access and is poking around would hit this early.

**SQLite canary rows** — a manifest in SQLite with a recognizable but fake investigation name. If gumd ever tries to execute it (because something is replaying or fuzzing the manifest queue) it's immediately suspicious.

**Fake API endpoints in gumape** — endpoints that look like they'd return sensitive data but instead log the request and return 404. `/api/v1/investigations/list`, `/api/v1/findings/export`. Anyone probing the API hits these before they find anything real.

**Filesystem honeypots on the SER8** — files with names like `gumpla_credentials.txt`, `investigation_notes.md`, `api_keys.env` in plausible locations that are actually canarytokens. If they're opened you get an immediate out-of-band alert.

The distinction between low-effort bots and targeted access is important. Bots hit everything systematically and loudly. Targeted access is slower, more deliberate, hits specific things. Your honeypots should be calibrated to catch the deliberate case — things that look valuable to someone who knows what Gumpla is, not generic credential files that every scanner hits.

The out-of-band alert path matters too. If the SER8 is compromised, an alert that goes to the SER8 is also compromised. The canary alert needs to go somewhere independent — a separate email, a phone notification, something that doesn't route through the compromised system. Canarytokens.org handles this well since the callback goes to their infrastructure, not yours.

On the single binary — one mitigation worth considering is that the wasmtime host (the part that loads and executes WASM blobs) and the API surface (gumape) run as separate processes with different system users and different privilege levels. A compromise of the API layer doesn't automatically get you WASM execution capability. Not perfect separation but raises the cost of a full compromise.

Want to go deeper on the canary token implementation or the privilege separation between gumape and the wasmtime host?