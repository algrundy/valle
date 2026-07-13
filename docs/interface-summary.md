Interface block summary

interface is Gumlang’s explicit foreign-computation boundary.

Core Gumlang remains rigid and declarative:

fact
view
query
search
compare
flow
action

Those blocks compile into typed plans executed by Gumpla-owned native engines.

interface is different. It does not describe the internal algorithm. It describes how Gumpla invokes an external WASM component safely.

interface custom.resolve_entities {
    component: "wasm/blake3:abc123"
    world: "gumpla:interface/entity-resolver@1"
    input {
        candidates: from candidate_entities
    }
    output {
        results: resolved_candidates
    }
    allow {
        documents.read {
            collection: "corporate-registrations"
            max_documents: 1000
        }
    }
    limits {
        memory: 128mb
        timeout: 30s
        fuel: 20_000_000
        host_calls: 500
    }
}

Default security model

An interface receives no ambient authority.

By default, it has no access to:

filesystem
network
environment
clock
randomness
subprocesses
ClickHouse
Tantivy
MinIO
credentials
Gumd internals

Omitted permission means denied.

The component only receives its declared typed inputs and may only produce its declared typed outputs.

allow block

allow grants narrow host capabilities.

Permissions should be named and resource-scoped:

allow {
    net.connect [
        "api.openalex.org:443"
    ]
    object.read [
        "documents/sec/*"
    ]
    facts.emit {
        namespace: "experimental.entity_scores"
        max_rows: 100_000
    }
}

Avoid broad permissions such as:

allow {
    network
    filesystem
    database
}

The plugin should receive coarse WIT functions, not raw credentials or arbitrary SQL access.

Component definition

The component reference identifies immutable executable logic:

component: "wasm/blake3:abc123"

The WIT world defines the typed contract:

world: "gumpla:interface/entity-resolver@1"

Gumlang does not need to understand the component’s internal implementation. The component may have been written in Rust or another language capable of targeting the WASM Component Model.

Gumlang only describes:

component identity
WIT contract
input bindings
output bindings
capability grants
execution limits

Interface IR

The compiled form should look roughly like:

pub struct InterfacePlan {
    pub component: ComponentRef,
    pub world: WitWorldRef,
    pub inputs: Vec<InputBinding>,
    pub outputs: Vec<OutputBinding>,
    pub grants: Vec<CapabilityGrant>,
    pub limits: ExecutionLimits,
}

InterfacePlan describes invocation, not the plugin’s algorithm.

Runtime enforcement

Before execution, Gumd should:

resolve and pin the immutable component
verify its hash
verify its WIT world
inspect its imports
ensure imports are a subset of allowed capabilities
apply memory, time, fuel, and host-call limits
invoke it through Wasmtime
validate its typed output
record completion or failure through Snoop

The runtime boundary is authoritative. Compiler validation alone is not enough.

Relationship to other blocks

Core block
    → typed native plan
    → Gumpla executor
Interface block
    → typed invocation plan
    → external WASM component
Action block
    → approved side-effect plan
    → external action runner

interface is for bounded computation and transformation.

action remains for intentional side effects such as notifications, publication, or external delivery.

Core rule

Interface components may perform foreign computation, but they do not gain foreign authority.

That gives Gumpla a clean escape hatch without weakening the deterministic, capability-scoped core.