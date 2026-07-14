Smart call on holding open source. The user base self-selects when access is controlled, and who uses the tool matters as much as what the tool does.

On security — let's go through it systematically. Starting with the highest risk surfaces:

---

**1. WASM Execution — Highest Priority**

The wasmtime store per invocation is your primary sandbox. The critical things to enforce explicitly because wasmtime doesn't restrict them by default:

**Filesystem access** — WASI gives filesystem access by default. You need to explicitly scope it. A fact block should only see the specific MinIO-downloaded artifact it's processing, nothing else. Flow blocks need no filesystem access at all. The wasmtime `WasiCtxBuilder` lets you mount specific preopened directories — use it to give each component exactly the paths it needs and nothing more.

```rust
let wasi = WasiCtxBuilder::new()
    .preopened_dir(artifact_dir, "/data")?  // only this dir
    .build();
```

**Network access** — WASM components should have zero direct network access. All network operations go through host capabilities (ingest-facts, run-query, submit-flow). If a component tries to make a raw network call it should fail. Wasmtime's WASI doesn't give network access by default which is good, but verify this explicitly.

**CPU and memory limits** — fuel-based execution limits prevent infinite loops or runaway computation in a malicious or buggy component. Set fuel per invocation:

```rust
store.set_fuel(10_000_000)?; // adjust based on expected block complexity
```

Memory limits via the wasmtime `Config`:

```rust
let mut config = Config::new();
config.max_wasm_stack(1024 * 1024); // 1MB stack
```

**The PGP signing mechanism for flow blocks specifically** — flow blocks are the highest risk because they submit browser automation plans to gumitm. A malicious flow block could submit a plan that exfiltrates data, hits unintended targets, or causes legal issues by crawling things you shouldn't be crawling. Every flow block WASM blob should be PGP signed by a key you control before gumd will load and execute it. The verification happens in gumd before the wasmtime instantiation:

```rust
fn verify_component(bytes: &[u8], signature: &[u8], trusted_keys: &Keyring) -> Result<()> {
    // verify signature against trusted keyring
    // reject if not signed by a trusted key
    // only then proceed to wasmtime instantiation
}
```

Query, search, compare, view blocks are lower risk since they only produce read receipts against your own data. Fact blocks are medium risk. Flow and action blocks are highest risk and should require signing.

---

**2. Data Ingestion**

**Magic byte validation** — never trust file extensions. A file named `data.tsv` could be anything. Check magic bytes before processing:

- ZIP: `PK\x03\x04`
- PDF: `%PDF`
- PE executable: `MZ`
- ELF executable: `\x7fELF`
- Script shebangs: `#!`

Reject anything that doesn't match the expected format regardless of extension.

**Zip bomb protection** — if you ever decompress archives as part of ingestion, set hard limits on decompressed size before fully extracting. A 1KB zip that expands to 1TB will kill your system. The safe pattern:

```rust
// Never decompress more than N bytes
const MAX_DECOMPRESSED: u64 = 1024 * 1024 * 512; // 512MB hard limit
```

Stream-decompress with a running byte counter and abort if the limit is hit.

**CSV/TSV injection** — if any data ever flows from ingestion into something that renders it (gumware, an export), fields starting with `=`, `+`, `-`, `@` can be formula injection vectors in spreadsheet contexts. Sanitize or quote those fields on output. Less of a concern since gumware is Godot not a web spreadsheet, but worth noting for any export functionality.

**SSRF in flow blocks** — a flow block that submits a capture plan to gumitm could theoretically target internal network addresses (`192.168.x.x`, `10.x.x.x`, `localhost`) rather than external sites. Gumitm needs a URL allowlist/denylist that blocks internal network ranges before forwarding to Deno workers. This is especially important if gumitm ever runs in a cloud environment where internal metadata endpoints (`169.254.169.254` AWS metadata) exist.

**What the capture pipeline actually executes** — gumnet/gumsum receive bytes from gumitm and extract text/metadata. They should never execute content. The ONNX NER pipeline processes text as data. Gumsum's PDF extraction should use a library that doesn't execute embedded JavaScript (some PDF libraries do). Worth auditing which PDF library you're using for this specifically — `lopdf` in Rust is safe, `pdfium` bindings execute more of the PDF spec including JS. Stick to extraction-only libraries.

---

**3. Supply Chain**

**`cargo audit`** — run this in CI on every dependency update. The RustSec advisory database tracks known vulnerabilities in crates. Set it up to fail builds on high-severity advisories.

**`cargo deny`** — lets you define allowed licenses, banned crates, and duplicate version policies. Useful for catching dependency surprises before they land.

**Deno worker sandbox** — Deno's permission model is one of its genuine strengths. Your Deno workers should be invoked with explicit minimal permissions:

```
deno run --allow-net=specific-domains --allow-read=/tmp/captures --no-prompt worker.ts
```

No `--allow-all`. Enumerate exactly what the worker needs. The `--no-prompt` flag prevents Deno from asking for additional permissions at runtime.

**Pingora/gumitm** — this sits between Deno and the internet, which is exactly the right place for a trust boundary. Gumitm should enforce robots.txt compliance, rate limiting, URL denylist, and request/response logging here. It's your last line of defense before traffic leaves your network.

---

**4. Operational**

**SER8 exposure** — if the SER8 is your services host, it should not be directly internet-facing. ClickHouse, MinIO, and SQLite should only be accessible on the local network or over a VPN (Tailscale is the simplest option). Gumape is the only thing that should have any external exposure, and only for authenticated API calls.

**MinIO access controls** — create per-service MinIO credentials with bucket-level permissions. Gumnet only needs write access to the capture bucket. Gumcraft only needs write access to the facts artifact bucket. Gumd needs read access to WASM blobs. No service should have admin credentials.

**ClickHouse network exposure** — ClickHouse by default listens on all interfaces. Lock it to localhost or the local network interface only in `config.xml`. Create per-service users with table-level permissions — gumsnoop can only write to `gumpla_ops.snoop_log`, gumcraft can only write to `gumpla.facts`, etc.

**SQLite file permissions** — 600 (owner read/write only). If gumd is the sole writer this is enforced at the OS level as a backstop.

---

**5. For Users Specifically**

This is the most important category once Gumpla is in other people's hands.

**Investigation data isolation** — if multiple users ever share an instance, their investigation data must be completely isolated. The instance-per-tenant architecture you already chose handles this by construction — no shared ClickHouse means no cross-tenant data leakage.

**What Gumpla knows about investigation targets** — every query, every entity searched, every flow capture is logged in snoop. If someone is investigating a sensitive target (a law enforcement agency, a political figure, a corporation with legal resources) and the Gumpla instance is compromised, that snoop log reveals what the investigator was looking at. Snoop data is sensitive. Encrypt it at rest. Consider retention limits — snoop logs older than N days get purged unless explicitly retained.

**PGP for flow blocks as a trust model** — extend this to the user-facing workflow. If a user wants to run a flow block someone else wrote, they should be able to verify who signed it before running it. This is the difference between "someone sent me a .gum file, should I run it?" having a clear answer (check the signature, verify the key) versus being a judgment call.

**The exfiltration risk** — a malicious flow block submitted by a user (in a future multi-user scenario) could potentially capture data and exfiltrate it through the action block mechanism. The action block allowlist (only approved executables can run) plus the WASM permission model (no network access from within WASM) limits this, but gumitm's URL denylist for internal addresses is your backstop against an action block or flow block being used to pivot into the local network.

---

What do you want to dig deeper on first — the wasmtime permission enforcement, the PGP signing mechanism for flow blocks, or the gumitm URL filtering?