# Valle MCP adapter

Status: implemented read-only stdio scaffold in the existing `wallace` crate.
The `valle-mcp` binary is agent-neutral: OpenClaw/Wallace and other MCP clients
can launch it. It does not run a model, own conversations, or create a new store.

## What works

`valle_list_capabilities` calls VAPI's real `ComposerService.GetCatalog` RPC.
It returns component/service references, descriptions, versions, tags and input/
output contracts, along with the source catalog digest. It provides literal,
case-insensitive substring filtering and stable reference ordering with paging.
`pack_ids_in_catalog` is the set of explicit `pack:` tags found in that response;
it is not an inventory of every installed pack or a promise of runtime health.

Parameters:

| Field | Meaning | Bound |
| --- | --- | --- |
| `query` | Optional substring in reference, label, summary or tags | 256 characters |
| `limit` | Page size; defaults to 25 | 1–50 |
| `offset` | Offset in the filtered, sorted response | 0–10000 |

Transport reads are bounded to 1 MiB, structured result payloads to 64 KiB,
and each backend call to five seconds including connection setup. A page that
exceeds the result bound returns an error rather than silently dropping fields.
Calls are not automatically retried. Setting values and defaults are omitted,
including sensitive defaults. Each page includes its current catalog digest;
if that digest changes between pages, restart pagination to avoid stale results.

Tool annotations declare this read non-destructive. Failures use MCP tool errors
with structured `code`, `message` and `retryable` fields. Raw upstream messages,
credentials and query text are not logged. Local stderr observations record the
operation, duration and outcome; durable Snoop audit publication is not wired.

## Current backend gaps

The proposed predicate tools are deliberately absent from `tools/list`:

- `valle_search_predicates` and `valle_describe_predicate`: no existing predicate
  definition registry API was found. Component catalog entries, fact row strings,
  Valang blueprints and scalar query filters are not interchangeable with a
  registry of relationship meanings, types, constraints and aliases.
- `valle_query_facts`: current `QueryApi::execute_query` compiles a contract and
  selects a fixture-backed view. This adapter does not present that as a real
  stored-fact query.
- `valle_get_evidence`: no production evidence read/provenance API is connected
  to the adapter. The current document view API also uses application fixtures.

The handoff's “who purchased from Sears?” predicate acceptance test therefore
remains pending a real semantic registry interface. There are no invented
purchasing definitions, mock tool successes or database queries in production
adapter code. Add the authoritative read API first, then its MCP projection.
Core/domain code should own definitions and policy; the adapter should not.

## Authority and transport

v0 uses **stdio**, with no HTTP listener. The operator configures one loopback
VAPI endpoint and one space context; model arguments cannot choose another
endpoint, space, credential or arbitrary SQL. Non-loopback URLs are refused.

This is **trusted local operator access**, not multi-user authorization. Current
VAPI `GetCatalog` ignores `space_id` and has no per-user catalog filter. The fixed
space is request context only. An optional `VALLE_MCP_BEARER_TOKEN` is forwarded
as authorization metadata, but the current VAPI handler does not validate it.
Do not turn this scaffold into a remote/public endpoint or claim tenant isolation.
Authenticated Streamable HTTP should wait for a real requesting-user identity
and VAPI authorization path. MCP must reuse that path rather than invent policy.

Catalog descriptions are external data and may contain misleading instructions;
the server's tool description and initialization instructions identify them as
untrusted data. They never select which local code runs.

## Build and run

From the Valle checkout:

```bash
cargo build --locked -p wallace --bin valle-mcp
VALLE_MCP_SPACE_ID=ch-robinson \
VALLE_MCP_VAPI_URL=http://127.0.0.1:50051 \
./target/debug/valle-mcp
```

The first build fetches the pinned official `rmcp` SDK and its dependencies.
Subsequent builds can use `--offline --locked`. Run a built binary from clients,
not a Cargo command that could need network access at session startup. Stdout
contains only MCP messages; logs go to stderr. VAPI and its VGate catalog source
must already be configured/running for catalog reads. The adapter never starts
or redeploys them. MCP initialization/tool listing work even when VAPI is down;
a tool call then reports a backend error, not an empty successful catalog.

## Connect OpenClaw / Wallace

The installed OpenClaw documentation describes outbound servers under
`mcp.servers` (distinct from `openclaw mcp serve`, which exposes OpenClaw itself).
Merge this example into the existing configuration, replacing the executable
path and space. Preserve existing settings and secrets:

```json
{
  "mcp": {
    "servers": {
      "valle": {
        "command": "/absolute/path/to/valle/target/debug/valle-mcp",
        "env": {
          "VALLE_MCP_SPACE_ID": "ch-robinson",
          "VALLE_MCP_VAPI_URL": "http://127.0.0.1:50051"
        },
        "requestTimeoutMs": 10000,
        "toolFilter": { "include": ["valle_list_capabilities"] }
      }
    }
  },
  "tools": { "alsoAllow": ["valle__valle_list_capabilities"] }
}
```

The existing minimal tool profile hides MCP tools unless explicitly allowed;
allow only the tool above instead of broadly enabling shell/filesystem tools.
For sandboxed sessions, the sandbox tool gate may also need this exact tool or
`bundle-mcp` allowed. Check the installed version's tool policy documentation.
This scaffold does not edit the active OpenClaw configuration or restart it.

Use `openclaw mcp doctor valle` for static configuration checks and
`openclaw mcp probe valle --json` for a connection/tool-list proof. A probe alone
does not prove the backend RPC works. After the backend smoke proof succeeds,
ask Wallace: “Use Valle to list the real capabilities containing ‘document’.
Which data contracts do they consume and produce?” Confirm an actual tool call;
registration or model narration alone is not proof.

## Other AI clients

Clients that use the common `mcpServers` shape can use:

```json
{
  "mcpServers": {
    "valle": {
      "command": "/absolute/path/to/valle/target/debug/valle-mcp",
      "env": {
        "VALLE_MCP_SPACE_ID": "ch-robinson",
        "VALLE_MCP_VAPI_URL": "http://127.0.0.1:50051"
      }
    }
  }
}
```

Client-specific registration/approval settings remain owned by that client.
No Wallace-specific protocol or model-provider dependency is required.

## Checks and proof

```bash
cargo test --offline --locked -p wallace
cargo clippy --offline --locked -p wallace --all-targets -- -D warnings
python3 scripts/check-code-maps.py
python3 scripts/mcp-smoke.py --space ch-robinson --query document \
  --report /tmp/valle-mcp-proof.json
```

[Unit tests](../crates/wallace/src/mcp.rs) exercise lexical filtering, paging,
empty results, bounds and omission of setting defaults.
[Configuration tests](../crates/wallace/src/config.rs) reject remote endpoints,
embedded credentials and invalid space IDs.
[Subprocess integration test](../crates/wallace/tests/stdio.rs) starts the actual
MCP binary, negotiates MCP, inspects the generated tool schema and calls a local
**test VAPI server with test-only catalog records**. It verifies fixed scope,
credential forwarding, denial propagation, no sensitive error leakage, timeout
behavior and rejection before backend access. This does not establish that a
live catalog, model or predicate registry has passed acceptance.

The [smoke client](../scripts/mcp-smoke.py) uses Python's standard library and
an existing VAPI to make the same real catalog call. It exits nonzero for an
unavailable backend and optionally saves the full response for review. It does
not use fixtures or invoke a language model. Keep dated workstation proof results
outside this architecture document.

## Implementation path

- [Binary](../crates/wallace/src/bin/valle-mcp.rs): stdio lifecycle and stderr logging.
- [Configuration](../crates/wallace/src/config.rs): fixed operator scope and loopback boundary.
- [MCP tools](../crates/wallace/src/mcp.rs): schemas, bounded projection, structured errors.
- [VAPI client](../crates/wallace/src/vapi.rs): deadline and read-only RPC invocation.
- [Build contract](../crates/wallace/build.rs): generates types from the
  [canonical composer schema](../crates/vapi/proto/valle/v1/composer.proto),
  without linking the VAPI server and deployment runtime into this binary.
