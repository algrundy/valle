# Valle functionality and code map

Start here when joining the codebase or returning without conversation history.
This is a map of the working tree inspected on 2026-10-25, not a deployment
inventory or a claim that every path has passed a live test. Follow the linked
implementation before relying on older design notes. Source links use filenames
and named symbols rather than line numbers, which move during edits.

## Repository ownership

Keep sibling checkouts under one directory for the cross-repository links below.
Each repository's own map uses repository-relative source links.

| Repository | Responsibility | Reading guide |
| --- | --- | --- |
| Valle | Contracts, compilation, admission, deployment, execution and routing | This document |
| Sact | Resident native services and their common runtime | [Sact map](../../sact/docs/code-map.md) |
| Vact | Wasm guest SDK, processors, packaging and signed publication | [Vact map](../../vact/docs/code-map.md) |
| Valagent | Bounded model/tool loop, role restrictions and reviewer service | [Agent map](../../valagent/docs/code-map.md) |
| Vux | Investigation desktop, document storage, builder and control-plane client | [Vux map](../../vux/docs/code-map.md) |

## The two flows to read first

Deployment turns a description into running processes. Scheduling gives an
already deployed process work. A healthy deployment has not necessarily run a
job, and an admitted job has not necessarily produced a result.

```mermaid
flowchart LR
  Drawing[Saved Vux composition] --> Vapi[VAPI validation and lowering]
  Vapi --> Inbox[Valled submission inbox]
  Operator[Operator Valang submission] --> Inbox
  Inbox --> Compile[Compile and pin deployment]
  Compile --> K3s[k3s activation and health]
  Request[Schedule request] --> Plan[Resolve active plan]
  K3s --> Plan
  Plan --> Outbox[PostgreSQL outbox]
  Outbox --> Nats[NATS delivery]
  Nats --> Worker[Vworker authorization]
  Worker --> Native[Native Sact service]
  Worker --> Wasm[Wasm component]
  Native --> Result[Durable result references]
  Wasm --> Result
  Result --> Roster[Vroster output catalog and configured routes]
```

The result-to-Vroster leg applies to worlds with configured workflow routes.
An unrouted native job can finish with a durable result envelope without a
Vroster workflow or automatic presentation in Vux.

## Find a capability

| Capability and entry point | Implementation to follow | Contract and evidence |
| --- | --- | --- |
| Parse and validate `.val` source | [valang compiler](../crates/valang/src/compiler.rs): `compile`; [grammar](../crates/valang/src/valang.pest), [validation](../crates/valang/src/validate.rs), [manifest](../crates/valang/src/manifest.rs) | [Compiler tests](../crates/valang/tests/compiler.rs), [runtime policy tests](../crates/valang/tests/runtime_policy.rs) |
| Submit a world or inspect a submission | [submit CLI](../crates/valled/src/cli/submit.rs), [status CLI](../crates/valled/src/cli/status.rs), [submission persistence](../crates/valled/src/data/pgsql/pgpieces/submissions.rs) | [Submission tests](../crates/valled/src/tests/submission_test.rs) |
| Compile admitted source and activate a deployment | [daemon](../crates/valled/src/daemon/mod.rs): `compile_submission`, `actuate_and_verify`; [planner](../crates/valled/src/deploy/planner/mod.rs): `compile`, `attach_native_services` | [Staged activation tests](../crates/valled/src/tests/staged_activation_test.rs), [planner tests](../crates/valled/src/tests/planner_test.rs) |
| Render and operate k3s resources | [Kubernetes renderer](../crates/valled/src/deploy/kubernetes.rs): `render`; [k3s actuator](../crates/valled/src/deploy/runtime/k3s/actuate.rs), [observation](../crates/valled/src/deploy/runtime/k3s/observe.rs) | [Actuator tests](../crates/valled/src/deploy/runtime/k3s/tests.rs), [k3s integration tests](../crates/valled/src/tests/k3s_test.rs) |
| Seal backend resources for a native service | [resource provider](../crates/valled/src/deploy/security/service/provider.rs), [mounted resource source](../crates/valled/src/deploy/security/service/mounted.rs), [worker preparation](../crates/vworker/src/service_resources.rs) | [Core security envelope](../crates/core/src/security.rs), [security tests](../crates/valled/src/deploy/security/test.rs) |
| Schedule work with a stable retry identity | [schedule CLI](../crates/valled/src/cli/schedule.rs), [control plane](../crates/valled/src/service/mod.rs): `ControlPlane::schedule`, [job transaction](../crates/valled/src/data/pgsql/pgpieces/jobs.rs) | [ScheduleRequest](../crates/valled/src/proto/domain.rs), [idempotency tests](../crates/valled/src/tests/schedule_idempotency_test.rs) |
| Publish admitted jobs to NATS | [outbox relay](../crates/valled/src/transport/dispatch.rs): `OutboxRelay::relay_once` | A database commit admits the job; broker acknowledgment precedes marking its outbox row published |
| Authorize and execute native service work | [native executor](../crates/vworker/src/native_service_executor.rs): `execute_job`; [HTTP adapter](../crates/vworker/src/adapters/native_service.rs), [service runner](../crates/vworker/src/runner/service.rs) | [NativeServiceInvocation / NativeServiceResult](../crates/core/src/services.rs), [service runner tests](../crates/vworker/tests/service_runner.rs) |
| Authorize and execute Wasm work | [pinned authorizer](../crates/vworker/src/authorizer.rs), [component executor](../crates/vworker/src/executor.rs), [Wasmtime adapter](../crates/vworker/src/adapters/wasmtime.rs), [host operations](../crates/vworker/src/adapters/wasm/host.rs) | [System runner tests](../crates/vworker/tests/system_runner.rs), [Wasmtime tests](../crates/vworker/tests/wasmtime.rs) |
| Acknowledge, retry or dead-letter deliveries | [shared runner](../crates/vworker/src/runner/common.rs): `process_delivery`, `publish_outputs`, `publish_references`; [NATS adapter](../crates/vworker/src/adapters/nats/work.rs) | [Runner tests](../crates/vworker/tests/runner.rs); success includes output publication before delivery acknowledgment |
| Route outputs into downstream jobs | [workflow engine](../crates/vroster/src/workflow.rs): `plan_result`, `process_workflow_message`; [store](../crates/vroster/src/store.rs): `record_workflow_result`, `relay_workflow`, `lookup_outputs` | [Workflow contract](../crates/core/src/workflow.rs), [pipeline recovery proof](../scripts/k3s-pipeline-proof.py) |
| Observe worker lifecycle and reconcile failures | [runtime event consumer](../crates/valled/src/transport/runtime_events/consumer.rs), [deadlines](../crates/valled/src/transport/runtime_events/deadlines.rs), [reconcile CLI](../crates/valled/src/cli/reconcile.rs) | [Runtime event tests](../crates/valled/src/tests/runtime_events_test.rs), [reconcile tests](../crates/valled/src/tests/reconcile_test.rs) |
| Admit and discover signed component releases | [VGate routes](../crates/vgate/src/routes.rs): `router`; [signatures](../crates/vgate/src/signing.rs), [release store](../crates/vgate/src/store.rs) | [ComponentRelease](../crates/core/src/releases.rs); native-service descriptors have a separate registration path |
| Discover capabilities and query stored assertions from an MCP client | [MCP adapter](../crates/wallace/src/mcp.rs): `ValleMcp`; [VAPI fact bridge](../crates/vapi/src/services/facts.rs): `FactApi` | [Setup and limits](wallace-mcp.md), [stdio integration test](../crates/wallace/tests/stdio.rs), [local query launcher](../scripts/wallace-query-dev.py); exact stored-fact filters, evidence opening and semantic registry pending |
| Index opted-in page text and open exact citations through Wallace | [Vroster result planning](../crates/vroster/src/workflow.rs), [VAPI index consumer](../crates/vapi/src/services/execution/page_index.rs), [Vsearch](../crates/vsearch/src/lib.rs) | [Deployed workflow and live regression](page-search-happy-path.md) |
| Save, validate and submit a visual composition | [Composer API](../crates/vapi/src/services/compose/mod.rs), [validation](../crates/vapi/src/services/compose/validation/mod.rs), [lowering](../crates/vapi/src/services/compose/lower.rs), [submission bridge](../crates/vapi/src/services/compose/submissions.rs) | [Composer protobuf](../crates/vapi/proto/valle/v1/composer.proto), [handoff tests](../crates/vapi/src/services/compose/handoff_test.rs), [revision tests](../crates/vapi/src/services/compose/revision_tests.rs) |
| Upload a PDF and schedule its deployed pipeline | [upload API](../crates/vapi/src/services/upload.rs), [execution API](../crates/vapi/src/services/execution.rs): `schedule_document`; [server gates](../crates/vapi/src/server.rs) | [API protobuf](../crates/vapi/proto/valle/v1/vapi.proto); ingress and scheduling are separately enabled loopback development paths |
| Ingest a bounded bulk PDF manifest and export verified evidence | [Bulk driver](../scripts/bulk-reports.py): `ingest`, `evidence_packet` | [Bulk guide](bulk-reports.md), [recovery and provenance tests](../scripts/test_bulk_reports.py); development operator path using the existing deployed extraction world |
| Register/activate a fact definition and run it as a resident service | [Shared blueprint contract](../crates/core/src/fact_blueprints.rs), [catalog CLI](../crates/valled/src/cli/transform.rs), [native scheduling authority](../crates/valled/src/proto/transform.rs) | [Fact service guide](fact-service.md), [deployment/proof launcher](../scripts/facts-dev.py), [deployed proof](../scripts/facts-proof.py); operator path with explicit fact-stage submission |

## Shared vocabulary

- [ObjectRef](../crates/core/src/objects.rs): immutable bytes identified by store,
  bucket, key, digest, size and media type. A reference is checked against bytes;
  its existence alone does not prove successful execution or semantic truth.
- [Job / TypedObjectRef](../crates/core/src/jobs.rs): execution input and contract.
  [ExecutionContext / DataScope](../crates/core/src/context.rs) carry identity,
  deadline and visibility. [Transport envelopes](../crates/core/src/transport.rs)
  carry jobs and terminal outputs between services.
- [Plans](../crates/core/src/plans.rs) pin execution authority. Requests do not
  replace a deployment's permissions, component versions or service endpoints.
- [Fact](../crates/core/src/facts.rs) is a shared knowledge-row contract.
  Extracted text, entity mentions and model assessments are not automatically
  verified facts.
- [NativeServiceDescriptor](../crates/core/src/services.rs) describes a resident
  process. A Vact component implements the guest ABI; it is not a service image.

## Existing acquisition-related crates

These have their own implementations; this map does not assert that they form
the agent's acquisition backend or that they are in the current k3s deployment.

| Crate | Start reading |
| --- | --- |
| Vproxy: bounded fetching and egress policy | [README](../crates/vproxy/README.md), [fetch](../crates/vproxy/src/fetch.rs), [policy](../crates/vproxy/src/policy.rs) |
| Vcapture: capture/page handling | [library](../crates/vcapture/src/lib.rs), [capture](../crates/vcapture/src/capture.rs) |
| Vnet: ingestion, storage and indexing | [README](../crates/vnet/README.md), [pipeline](../crates/vnet/src/pipeline.rs) |
| Vdupe: deduplication path | [README](../crates/vdupe/README.md), [library](../crates/vdupe/src/lib.rs) |
| Snoop: operator inspection | [README](../crates/snoop/README.md), [CLI](../crates/snoop/src/main.rs) |

## Boundaries to check before extending the system

1. **Native resources:** Core's `ServiceResourceKind` currently declares MinIO,
   PostgreSQL and ClickHouse. A Sact-side connection parser does not itself add
   deployment support. HTTP/browser targets and Solana resources need their
   corresponding Core/provider/rendering integration checked separately.
2. **Execution API:** VAPI has bounded, opt-in loopback PDF scheduling.
   `watch_execution` currently returns `unimplemented`. This is not a general
   authenticated agent submit/status/result/cancel API.
3. **Routes:** routed Vroster jobs carry one output reference per dispatch.
   Multi-input processors, such as RF analysis, need an explicit binding and
   scheduling strategy rather than an assumed automatic join.
4. **Release discovery:** signed Wasm component releases, configured native
   descriptors and deployed service instances are distinct records.
5. **Agent support:** the native reviewer works independently of the multi-step
   agent's unfinished Valle executor. A working service invocation does not
   establish that an agent can schedule arbitrary tools.

## Verification and continued reading

Run commands from this repository. These are entry points, not a claim they
were all run while writing this map. Some integration cases require services,
credentials or opt-in environment variables; inspect their test setup first.

```sh
cargo test --locked --offline -p valang
cargo test --locked --offline -p valled --lib
cargo test --locked --offline -p vworker --lib
cargo test --locked --offline -p vroster
python3 scripts/check-code-maps.py
```

For actual deployment procedures use [k3s development](k3s-development.md),
[deployed pipeline and recovery](k3s-pipeline.md), and the
[deployment runbook](deployment-runbook.md). For future edits, use the
[documentation maintenance guide](documenting-code.md).
