# Valle MCP adapter

Status: implemented read-only stdio catalog and stored-assertion queries in the existing `wallace` crate.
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

## Stored assertion queries

An MCP server describes callable tools, checks their arguments, and returns
structured results. The model chooses when to call a tool; it does not run
inside this server. Our existing Rust `rmcp` server handles the protocol and
stdio transport. This slice adds one read:

```text
Wallace / another MCP client
  → valle_query_facts (argument validation)
  → VAPI FactService.QueryFacts (fixed operator context)
  → resident fact service /v1/facts/query (authenticated, bounded read)
  → stored assertions in the fact ledger
```

`valle_query_facts` accepts optional exact `subject`, `predicate`, and `object` filters,
an optional `after` cursor, and `limit` (default 10, range 1–50). Omit filters
to browse. Copy IDs and predicates from results; do not invent their meanings.
For example, tool arguments can be:

```json
{"predicate":"mentions_identifier","object":"usdot:913300","limit":5}
```

Results preserve the native `facts` and `next_after` page, including definition
revisions/digests, source object references, evidence locators, and review status.
Empty results are successful empty pages. Backend failure is a structured error.
This tool does not open or independently verify original evidence; the explicit
`evidence_content_verified_by_this_tool` field is false. `unreviewed` assertions
must not be presented as reviewed conclusions. Pagination reads current data,
not a frozen snapshot; concurrent inserts require a fresh browse for completeness.

The new RPC is separate from the fixture-backed generic `QueryService`.
Backend responses are streamed with a 60 KiB cap and a four-second deadline;
MCP has a five-second deadline and 64 KiB structured-result cap. Reduce `limit`
on a size error; fields are never silently dropped. No automatic retries occur.

### Try the deployed ledger locally

From the Valle checkout, using the existing `pdf-acquisition` deployment:

```sh
cargo build --offline --locked -p vapi --bin vapi -p wallace --bin valle-mcp
python3 scripts/wallace-query-dev.py prove
python3 scripts/wallace-query-dev.py serve
```

For one command that starts the local bridge, queries it, prints the result,
and closes the local processes:

```sh
python3 scripts/mcp-smoke.py --local-facts --tool facts --space facts-lab \
  --predicate mentions_identifier --object usdot:913300 --limit 5 --print-result
```

For an MCP client that launches its own server, use this command instead of
manually copying the temporary port printed by `serve`:

```json
{
  "command": "python3",
  "args": ["/absolute/path/to/valle/scripts/wallace-query-dev.py", "mcp"]
}
```

In OpenClaw put this command/args under `mcp.servers.valle`, filter to
`valle_query_facts`, and allow `valle__valle_query_facts` in its tool profile.
The wrapper obtains temporary ports/credentials and forwards MCP over stdio;
it writes no setup messages to protocol stdout. It does not edit agent settings.

`prove` launches a temporary loopback port-forward and facts-only VAPI profile,
calls the actual stdio MCP binary, checks the known 2E assertion, verifies an
unknown subject returns empty, and follows one-record pages without duplicates.
It saves results under `.local-k3s/wallace-query/proofs/` and closes both local
processes. It neither invokes a model nor changes cluster deployments or data.

`serve` keeps that bridge open and prints the two MCP environment values.
Keep it running while an MCP client launches `target/debug/valle-mcp` with
those values. Ctrl-C closes the bridge and removes temporary credentials.
For the facts-only profile, allow `valle_query_facts` in the client's tool
filter; the catalog operation is unavailable in this profile.

### Operator configuration

For another local setup, set `VAPI_FACT_SERVICE_CONFIG` to a private JSON file:

```json
{
  "endpoint": "http://127.0.0.1:18086",
  "token_file": "/private/path/fact-service-token",
  "principal_id": "valle:vworker",
  "space_id": "valle:public",
  "deployment_id": "00000000-0000-0000-0000-000000000001",
  "binding_id": "document_facts",
  "context_space_id": "facts-lab"
}
```

The deployment ID and token must match the actual service. The example UUID
is a placeholder. The launcher obtains current values from the existing local
example deployment. Keep configuration/token files private (0600).

The endpoint must be loopback HTTP without credentials, path, query or fragment.
Redirects and proxy inheritance are disabled. Headers fix the upstream authority;
the native service enforces its binding's configured scope. `context_space_id`
is the local VAPI/MCP context and must match `VALLE_MCP_SPACE_ID`; it is distinct
from the worker's `space_id` header and the fact catalog namespace. The request
cannot change any of these settings or submit SQL.

VAPI refuses a non-loopback listener when fact access is configured.
`VAPI_FACTS_ONLY=true` starts only this read RPC without VGate/composer,
database migrations, fixture views, or scheduling endpoints. Without that mode,
the read RPC is also available in normally configured VAPI. Missing backend
configuration returns unavailable, never synthetic records.

This remains trusted local operator access, not multi-user authorization.
The forwarded service token is a service credential with broader native-service
authority; it stays in VAPI's private file and never enters MCP responses.
The facts-only gateway exposes just the query route. Do not expose it remotely.

## Current backend gaps

The proposed predicate tools are deliberately absent from `tools/list`:

- `valle_search_predicates` and `valle_describe_predicate`: no existing predicate
  definition registry API was found. Component catalog entries, fact row strings,
  Valang blueprints and scalar query filters are not interchangeable with a
  registry of relationship meanings, types, constraints and aliases.
- Semantic or arbitrary fact queries: `valle_query_facts` supports only the
  exact filters above. `QueryApi::execute_query` still selects fixture views.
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

## Upgrade the local fact reader for exact object lookup

From the Valle root on the prepared k3s dev stack, run
`python3 scripts/facts-dev.py images` and
`python3 scripts/facts-dev.py deploy-query`. This applies the fact index
migration and promotes a query-capable revision of the standalone
`document-facts` deployment in the same ledger scope. The acquisition world
keeps its pinned runners. The local launcher uses the upgraded reader once
its submission receipt is available. Restart its bridge and reload the
Wallace tool schema after building the updated VAPI and MCP binaries.

## Start Valle, Vux and Wallace together

Run `./run-valle.sh` from the Valle checkout. It checks the prepared local k3s
deployment, builds the local binaries from cached dependencies, starts VGate
and one full VAPI, and connects VAPI to the active `pdf-acquisition` fact binding.
Both MCP reads go through that API. The launcher starts Wallace and opens the
existing Vux desktop with the local API configured.

The command requires the existing k3s dev cluster, signed development release,
deployed acquisition world, sibling Vux checkout and `wallace`/`openclaw`
commands. Existing listeners on the VGate or VAPI ports are reported before
startup. The launcher reuses running VGate and VAPI units. Closing Vux or
interrupting the launcher stops only the VGate and VAPI
units, including the fact forward. The k3s workloads, shared infrastructure
forwards and Wallace services have their own lifecycle.

The launcher saves the `valle` server registration and two tool allowances in
OpenClaw’s active profile. It reuses matching configuration on later runs and
reports a conflicting existing `valle` registration for operator review.
Use `./run-valle.sh --check` to test the two backend reads and OpenClaw discovery
without opening the desktop. The read tools are available while VAPI is running.

## Connect OpenClaw / Wallace manually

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
        "toolFilter": { "include": ["valle_list_capabilities", "valle_query_facts"] }
      }
    }
  },
  "tools": { "alsoAllow": ["valle__valle_list_capabilities", "valle__valle_query_facts"] }
}
```

The existing minimal tool profile hides MCP tools unless explicitly allowed;
allow only the selected tools instead of broadly enabling shell/filesystem tools.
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

[Unit tests](../crates/wallace/src/tools.rs) exercise lexical filtering, paging,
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

## Adding a read tool

The [tool inventory](../crates/wallace/src/tools.rs) keeps the argument structs,
descriptions, validation, and calls together. Add an argument struct that
derives `Deserialize` and `JsonSchema` and rejects unknown fields. Implement
`ReadTool` with its name, description, validation, and one bounded backend read.
Register the struct in `tools::router` to expose it to MCP clients.

The shared wrapper builds the input schema with `rmcp`, declares read-only
annotations, rejects invalid arguments, bounds the structured response, and
reports safe errors and timings. The typed VAPI client still owns request scope,
credentials, and transport deadlines. Each tool's `read` implementation picks
the approved backend operation and projects the result for the model.

## Implementation path

- [Binary](../crates/wallace/src/bin/valle-mcp.rs): stdio lifecycle and stderr logging.
- [Configuration](../crates/wallace/src/config.rs): fixed operator scope and loopback boundary.
- [MCP server](../crates/wallace/src/mcp.rs) delegates tool listing and invocation
  to the router. [Tool definitions](../crates/wallace/src/tools.rs) own the
  inventory and shared read behavior.
- [VAPI client](../crates/wallace/src/vapi.rs): deadline and read-only RPC invocation.
- [Fact read bridge](../crates/vapi/src/services/facts.rs): authenticated native query,
  fixed binding/scope, response bounds and local-only server profile.
- [Fact RPC schema](../crates/vapi/proto/valle/v1/facts.proto): canonical query contract.
- [Local query launcher](../scripts/wallace-query-dev.py): existing-deployment proof and local bridge.
- [Build contract](../crates/wallace/build.rs): generates types from the
  [canonical composer schema](../crates/vapi/proto/valle/v1/composer.proto),
  without linking the VAPI server and deployment runtime into this binary.
