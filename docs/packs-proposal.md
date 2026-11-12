# Valle Pack Architecture Proposal

**Status:** Revised Architecture Proposal — Awaiting Review Before Implementation  
**Scope:** Reconciles the previous draft with Valle's governing architectural intent, verified repository behavior across `valle`, `sact`, `vact`, `valagent`, `vux`, `nils`, and `eli`, end-to-end configuration correctness, and a staged 6-milestone implementation plan. No application behavior is changed in this pass.

---

## 1. Governing Architectural Intent

Valle is a pack-driven information platform supporting substantially different domain applications on one shared runtime, storage, provenance, and workbench substrate:

- **Investigation Pack:** Acquire and preserve documents and websites; extract entities, claims, relationships, and timelines; manage hypotheses; and inspect findings with complete source provenance and explicit epistemic status.
- **Sensing Array Pack:** Coordinate bounded sensing missions—initially RF using HackRF Pro or RTL-SDR Blog V4 hardware—preserving measurements, observations, derived artifacts, and hardware/execution provenance, with camera, LiDAR, and cooperative multi-node arrays added later.

### Governing Responsibilities

| Layer / System | Governing Responsibility |
| :--- | :--- |
| **Valle Core** | Deployment, supervision lifecycle, information pipelines, immutable provenance, object storage, indexing, querying, and sandboxed/resident job processing (`valle-core`, `valang`, `valled`, `vworker`, `vroster`, `vgate`, `vapi`, `snoop`). |
| **Packs** | Domain capabilities, components, native workers/services, schemas, workbench views, blueprint templates, and default configuration (`investigation`, `sensing-array`). |
| **Modes** | Tailored user experiences in Vux (`Intelligence`, `Mission`, `Engineering`) providing progressive disclosure of complexity over the **same** blueprint and runtime architecture—never separate execution engines. |
| **Blueprints** | Inspectable compositions of components, systems, connectors, and execution policies lowered into authoritative Valang world deployments. |
| **Connectors** | Declared data movement and transport delivery behavior (`direct`, `dedupe`, and coordinated multi-artifact handoffs) between system ports. |
| **Execution Contracts** | Timing/deadlines, placement pools (`run-on` / host hardware affinity), resource limits, buffering, concurrency, and retry/idempotency rules. |
| **Vux** | Configuration, mission/pipeline operation, multi-pane visualization, and source-linked analysis. |
| **Nils** | Field-mission and resource coordination across Platform core (mission revisions, node work assignment, observation fusion, mission history) and Edge core (local mission execution, single-arbiter sensor scheduling, deterministic reactions, offline spooling). |
| **Eli** | Sensor control, hardware stream/bounded acquisition, and edge signal processing. |

### Architectural Invariants

1. **Coexistence:** Multiple packs load into the same Valle deployment and Vux workspace simultaneously so an investigation can directly cite and inspect sensing observations.
2. **Single Execution Architecture:** High-level modes (`Intelligence`, `Mission`) compile into inspectable blueprints (`Composition` revisions) deployed and executed through the same `VAPI → Valang → Valled → Vworker / Vroster` control and data planes used by `Engineering` mode.
3. **Pragmatic Sequencing:** Reuse existing, tested abstractions (`ComponentCatalog`, `NativeServiceDescriptor`, `Composition`, `vextract`, `vprose`, `vrf`, `rf-analyze`, `rf-compare`, `valagent-core`) and demonstrate both real packs before building a dynamic plugin framework.

---

## 2. Verified Codebase Findings and Unresolved Gaps (Implementation Facts)

Everything in this section reflects verified repository state as of this review, separating **Implemented behavior**, **Documented intent**, and **Missing or broken functionality**.

### 2.1 Composition → VAPI → Valang → Valled Deployment

- **Implemented behavior:**
  - `ComposerApi` ([`crates/vapi/src/services/compose/mod.rs`](../crates/vapi/src/services/compose/mod.rs)) implements `GetCatalog`, `SaveComposition`, `LoadComposition`, `ValidateComposition`, `PlanComposition`, `DeployComposition`, and `GetSubmissionStatus`.
  - When `VAPI_DATABASE_URL` is configured ([`crates/vapi/src/server.rs`](../crates/vapi/src/server.rs)), `PgCompositionStore` persists immutable revisions in `compositions` and `composition_revisions` ([`0020_composition_revisions.sql`](../crates/valled/migrations/0020_composition_revisions.sql)), storing canvas layout alongside—but excluded from—the canonical `content_digest`.
  - `DeployComposition` loads a saved revision, resolves symbols against `VgateClient` in `resolve_with_components` ([`manifest.rs`](../crates/vapi/src/services/compose/manifest.rs)), compiles the lowered Valang source with `valang::compile` ([`crates/valang/src/compiler.rs`](../crates/valang/src/compiler.rs)), validates runner plans via `valled::deploy::planner::build_plans`, and enqueues the source into Valled's PostgreSQL inbox via `SubmissionInbox::submit_composition` ([`submissions.rs`](../crates/vapi/src/services/compose/submissions.rs)).
  - `VDaemon::compile_submission` ([`crates/valled/src/daemon/mod.rs`](../crates/valled/src/daemon/mod.rs)) compiles pending submissions, stages candidate revisions in `Deployer::deploy` ([`actuate.rs`](../crates/valled/src/deploy/actuate.rs)), actuates workloads via `RuntimeActuator` ([`kubernetes.rs`](../crates/valled/src/deploy/kubernetes.rs), `docker.rs`, `plan_only.rs`), verifies readiness, and promotes or cleans up atomically.
- **Documented intent:**
  - [`docs/vux-deployment.md`](vux-deployment.md) and [`docs/vapi-todo.md`](vapi-todo.md) establish `Composition` as Vux's authoring unit lowered by VAPI into Valang and deployed by Valled, with `docs/vux-deployment.md` explicitly noting that composer-lowered worlds deploy pods today but cannot yet process scheduled work.
- **Missing or broken functionality (correcting §6.3 of the previous proposal):**
  - The previous proposal claimed `lower_with_components` ([`crates/vapi/src/services/compose/lower.rs`](../crates/vapi/src/services/compose/lower.rs)) already lowers a connected graph into a routed world equivalent to [`ch-robinson.val`](../crates/valled/examples/ch-robinson/ch-robinson.val). **Verified false in three ways:**
    1. **No `routes:` emitted:** `lower_with_components` emits `world <id> { version: 1.0.0, systems: [...] }` without a `routes:` block. Neither `valang` (`WorldManifest.routes` in [`crates/valang/src/manifest.rs`](../crates/valang/src/manifest.rs)) nor `valled::deploy::planner::routes::attach` ([`routes.rs`](../crates/valled/src/deploy/planner/routes.rs)) infers dispatch routes from `reads`/`writes`; without explicit `routes:`, `Vroster` dispatches nothing.
    2. **Synthetic contract names fail job authorization:** `lower_with_components` invents synthetic edge contract names `format!("{producer}-{}", slug(port, "port"))` and unconnected output names `format!("{name}-{}", slug(&port.name, "port"))` instead of emitting the port's declared `ContractId` (`port.contract`). Both `ComponentBinding::authorize_descriptor` and `ComponentBinding::authorize_native_service_descriptor` ([`crates/core/src/plans.rs`](../crates/core/src/plans.rs)) require `descriptor.accepts ⊆ binding.accepts` and `descriptor.emits ⊆ binding.emits`, so scheduling real work against composer-lowered bindings fails authorization.
    3. **Omitted scope and execution policy:** `lower_with_components` never emits `world.scope` (defaulting every world to `Scope::Tenant`, whereas `ch-robinson.val` and `.local-k3s/sact-services/sact-services.val` require `scope: public`) and never emits `system.runtime` replica/elasticity policies.

### 2.2 `ComponentCatalog` and Native-Service Registration

- **Implemented behavior:**
  - `ComponentCatalog` ([`crates/core/src/components.rs`](../crates/core/src/components.rs)) is embedded on both WASM `ComponentDescriptor` and resident `NativeServiceDescriptor` ([`crates/core/src/services.rs`](../crates/core/src/services.rs)).
  - `Valled` loads native descriptors at startup from `VALLED_NATIVE_SERVICE_DESCRIPTORS_JSON` (`Deployer::new` in [`actuate.rs`](../crates/valled/src/deploy/actuate.rs)) and binds `uses: <service_id>@<version>` declarations in `planner::attach_native_services` ([`planner/mod.rs`](../crates/valled/src/deploy/planner/mod.rs)).
  - Vux's Electron shell includes a local projection helper `nativeServicesFromJson` ([`../vux/desktop/native-catalog.cjs`](../../vux/desktop/native-catalog.cjs)) for desktop inspection, omitting `configuration` definitions.
- **Documented intent:**
  - [`docs/vapi-todo.md`](vapi-todo.md) specifies `VGate` as the single release inventory (`wasm_component` and `oci_service`) so `VAPI` never maintains a competing registry.
- **Missing functionality:**
  - `VGate` ([`crates/vgate/src/routes.rs`](../crates/vgate/src/routes.rs)) only stores and serves `ComponentRelease` (`/v1/component-releases`, `/v1/component-map`); it has no native-service release endpoint.
  - `ComposerApi::get_catalog` ([`compose/mod.rs`](../crates/vapi/src/services/compose/mod.rs)) and `catalog::from_component_map` ([`crates/vapi/src/catalog.rs`](../crates/vapi/src/catalog.rs)) only query `VgateClient`, excluding all Sact native services (`vextract`, `vprose`, `vfetch`, `vrf`). Any `Composition` referencing a native service fails `resolve_with_components` with `catalog_item_unavailable`.
  - Development descriptors generated in [`scripts/ch-robinson-dev.sh`](../scripts/ch-robinson-dev.sh) leave `catalog.configuration: []` empty even when `configuration_schema` is attached.

### 2.3 Silent Loss and Key Mangling of Configuration Settings

- **Implemented behavior:**
  - `Valang` already parses nested blocks (`ConfigValue::Object`) and lists (`ConfigValue::List`), and `Valled` projects `ConfigValue` into native `service.json` (`config_value` in [`planner/mod.rs`](../crates/valled/src/deploy/planner/mod.rs)) and WASM `ComponentBinding.configuration` (`runtime_configuration` in [`planner/aux.rs`](../crates/valled/src/deploy/planner/aux.rs)).
- **Missing or broken functionality (complete silent-loss path):**
  1. **Catalog default projection (`crates/vapi/src/catalog.rs::json_to_prost_value`):** Converts `serde_json::Value::Object(_)` to `Kind::NullValue(0)`, silently erasing any nested object default before Vux receives the catalog.
  2. **UI & protobuf field kinds (`components.rs::ConfigurationKind`, `composer.proto::SettingKind`, `../vux/src/lib/builder/model.ts::SettingValue`):** Only `Text`, `Number`, `Toggle`, `Choice`, and `TextList` exist; `SettingValue` in Vux is typed as `string | number | boolean | string[]`.
  3. **Composer setting validation (`crates/vapi/src/services/compose/validation/settings.rs` & `composition.rs`):** `ConfigurationKind::Number` checks only `number.is_finite()`, accepting fractional numbers (`12.5`) and integers `> 2^53` that lowering subsequently drops or truncates, while `composition.rs` rejects any setting key absent from `catalog.configuration` (`unknown_setting`).
  4. **Valang lowering (`crates/vapi/src/services/compose/aux.rs::settings_block`):**
     - **Fractional numbers silently dropped:** `Kind::NumberValue(n)` with `n.fract() != 0.0` hits `continue` (e.g., `minimum_snr_db: 12.5` on `rf-analyze` vanishes silently).
     - **Nested objects silently dropped:** `Kind::StructValue(_)` hits `_ => continue` (dropping Sact `bindings`, `input`, `output`, `execution_scope`, `gains_db`).
     - **Numeric/structured list items silently stripped:** `ListValue` `filter_map`s only non-empty `StringValue`s, stripping numbers (`sample_rates_hz: [2048000]`), booleans, and objects.
     - **Empty lists and blank strings silently dropped:** `if items.is_empty() { continue; }` drops both `[]` and emptied numeric lists; blank/whitespace `StringValue`s fall through to `_ => continue`.
     - **`NullValue` silently dropped:** `Kind::NullValue(_)` hits `_ => continue`.
     - **`snake_case` setting keys silently mangled (missed by previous draft):** `settings_block` formats every setting name through `slug(key, "setting")`, rewriting `_` and `.` to `-`! Keys declared in [`../vact/catalog/rf-analyze.json`](../../vact/catalog/rf-analyze.json) (`fft_size`, `maximum_windows`, `minimum_snr_db`) and [`../sact/services/rust/vrf/src/config.rs`](../../sact/services/rust/vrf/src/config.rs) (`space_id`, `sample_rates_hz`, `gains_db`) become `fft-size`, `space-id`, etc., causing immediate startup rejection in [`../vact/functions/rf-analyze/src/lib.rs`](../../vact/functions/rf-analyze/src/lib.rs) (`"unknown RF configuration key"`) and Sact `#[serde(deny_unknown_fields)]` services—even though `valang.pest` `identifier` already allows `_` and `.`!

### 2.4 Valang Numeric Representation

- **Implemented behavior:**
  - [`crates/valang/src/valang.pest`](../crates/valang/src/valang.pest) defines `number = @{ "-"? ~ ASCII_DIGIT+ ~ value_boundary }`. [`parser.rs`](../crates/valang/src/parser.rs) parses `number` into `Value::Int(i64)` ([`value.rs`](../crates/valang/src/value.rs)), and `compiler.rs::to_config` lowers it to `ConfigValue::Int(i64)` ([`manifest.rs`](../crates/valang/src/manifest.rs)).
- **Missing or broken functionality:**
  - `Value` and `ConfigValue` have no decimal/floating-point variant.
  - **Silent `.val` misparse trap:** Because `value = _{ block | list | string | boolean | number | plain_ident }` falls back to `plain_ident = @{ (ASCII_ALPHANUMERIC | "_" | "-" | "." | ":" | "/" | "|")+ }`, writing `minimum_snr_db: 12.5` directly in `.val` source today does **not** raise a syntax error: `number` fails at `.`, and `plain_ident` silently parses `12.5` into `ConfigValue::Text("12.5")` (a JSON string `"12.5"` rather than numeric `12.5`).
  - `ConfigValue` and `ValangManifest` derive `PartialEq, Eq` and compute deterministic BLAKE3 manifest digests ([`crates/valang/tests/compiler.rs`](../crates/valang/tests/compiler.rs)), so raw Rust `f64` cannot be embedded directly without a canonical `Eq`-safe wrapper.

### 2.5 Schema Validation Before Deployment and Hardcoded Planner Limits

- **Implemented behavior:**
  - `NativeServiceDescriptor` carries `configuration_schema: ObjectRef` pointing to JSON Schema Draft 2020-12 files (e.g., [`../sact/schemas/vextract-0.2.0.config.schema.json`](../../sact/schemas/vextract-0.2.0.config.schema.json), `vprose-0.2.0.config.schema.json`).
  - `planner::attach_native_services` ([`planner/mod.rs`](../crates/valled/src/deploy/planner/mod.rs)) checks `descriptor.validate()`, blocks user `with:` overrides of reserved Sact envelope keys (`schema_version`, `deployment_id`, `service_id`, `runtime`, `progress`), and checks contract subsetting.
  - Sact binaries validate strongly typed `#[serde(deny_unknown_fields)]` configs at container startup (`check-config` / `sact_runtime::bootstrap`).
- **Missing functionality:**
  - Neither `VAPI` nor `Valled` fetches or validates generated `service.json` or WASM `configuration` against `configuration_schema` prior to actuation. In [`scripts/ch-robinson-dev.sh`](../scripts/ch-robinson-dev.sh), `check_configs` shells out optionally to `python3 -c 'import jsonschema...'` after plan export.
  - No JSON Schema validation crate (`jsonschema`, `boon`, etc.) is currently present in `Cargo.lock` across `valle`, `sact`, `vact`, or `valagent`.
  - `planner/aux.rs` hardcodes `InvocationLimits { timeout_ms: 30_000, maximum_output_bytes: 16 * MIB, ... }` and `planner/mod.rs` hardcodes `request_timeout_seconds: 60` in `service.json`, whereas `vact-rf` supports up to `32 MiB` IQ (`MAX_IQ_BYTES`) and `vrf` bindings permit up to `60_000 ms` capture plus object-store commit overhead.

### 2.6 Execution Status, Multi-Input Routing, Cancellation, and Restart Recovery

- **Implemented behavior:**
  - `ControlPlane::schedule` ([`crates/valled/src/service/mod.rs`](../crates/valled/src/service/mod.rs)) atomically records `scheduled_jobs` + `dispatch_outbox` ([`jobs.rs`](../crates/valled/src/data/pgsql/pgpieces/jobs.rs)) with idempotency keys and `Vec<TypedObjectRef>` multi-input payloads; `OutboxRelay` ([`dispatch.rs`](../crates/valled/src/transport/dispatch.rs)) publishes to JetStream with `Nats-Msg-Id` deduplication.
  - `Vroster` ([`crates/vroster/src/workflow.rs`](../crates/vroster/src/workflow.rs), [`store.rs`](../crates/vroster/src/store.rs)) durably records `vroster_workflow_receipts`, `vroster_workflow_outbox`, and `vroster_output_catalog` (with scope-filtered `lookup_outputs`).
  - `RuntimeEventConsumer` ([`consumer.rs`](../crates/valled/src/transport/runtime_events/consumer.rs)) and `DeadlineMonitor` ([`deadlines.rs`](../crates/valled/src/transport/runtime_events/deadlines.rs)) track **worker/runner instance health** and recover heartbeat deadlines from PostgreSQL on `valled` restart. `Vworker` ([`common.rs`](../crates/vworker/src/runner/common.rs), [`native_service_executor.rs`](../crates/vworker/src/native_service_executor.rs)) emits per-job `AuditEvent`s (`Snoop`) and publishes `ResultEnvelope`s before ACKing JetStream messages.
- **Missing functionality:**
  - `ExecutionApi::watch_execution` ([`crates/vapi/src/services/execution.rs`](../crates/vapi/src/services/execution.rs)) returns `Status::unimplemented`; `schedule_document` only accepts `document.pdf` up to 16 MiB on loopback when `VAPI_LOCAL_SCHEDULING=true`.
  - **Multi-input join gap for RF:** `Vroster::plan_result` ([`workflow.rs`](../crates/vroster/src/workflow.rs)) dispatches **one single-input downstream job per emitted output** (`inputs: vec![TypedObjectRef]`). However, `vrf` emits *paired* `rf.capture.v1` + `rf.iq.v1` outputs per scan segment, and `rf-analyze` ([`../vact/functions/rf-analyze/src/lib.rs`](../../vact/functions/rf-analyze/src/lib.rs)) requires **both** inputs in a single 2-input `Job` (`job.inputs.len() == 2`). [`docs/k3s-pipeline.md`](k3s-pipeline.md) explicitly notes that RF multi-input joins are not supplied by `Vroster`'s current single-output routing.
  - **No job or mission cancellation path (`VALLE_GAP`):** As documented verbatim in [`../valagent/crates/valagent-rf/src/executor.rs`](../../valagent/crates/valagent-rf/src/executor.rs) (`VALLE_GAP`), Valle currently has no authenticated job-submission, result-query, or cancellation path from `Valled`/`VAPI` through `Vworker` to an in-flight `/v1/invoke`. Furthermore, in `sact-runtime` ([`../sact/crates/sact-runtime/src/server.rs`](../../sact/crates/sact-runtime/src/server.rs)), `SIGTERM` enters `draining` and lets in-flight requests continue for `shutdown_grace_seconds` before cancelling them.

### 2.7 `Vrf` Cleanup, Evidence Preservation, and Device Ownership

- **Implemented behavior (verified in [`../sact/services/rust/vrf/`](../../sact/services/rust/vrf/)):**
  - **Supervised child isolation & cleanup (`src/device/process.rs`, `src/device/lock.rs`):** `ProcessReceiver::capture` acquires an OS advisory lock `flock(LOCK_EX | LOCK_NB)` on `<state_dir>/locks/<blake3(driver:serial)>.lock` without ever unlinking the inode (`DeviceLock::acquire`), creates a `0700` per-capture `WorkDir` (removed on `Drop`), and spawns `vrf capture-worker` with `kill_on_drop(true)` and Linux `prctl(PR_SET_PDEATHSIG, SIGKILL)`. The child inherits the lock descriptor so parent death retains lock coverage until child death; `DeviceLock::drop` calls `flock(..., LOCK_UN)` only after `child.kill().await` / `child.wait()` reaps the worker. Dropping the HTTP handler future triggers `CancelOnDrop`, killing the child immediately. `vrf discover` ([`src/main.rs`](../../sact/services/rust/vrf/src/main.rs)) also acquires `DeviceLock` before opening hardware; `vrf probe` enumerates via `soapysdr::enumerate` without opening a stream.
  - **Evidence & idempotency (`src/app.rs`):** Authenticates `SACT_AUTH_TOKEN_FILE` and `space_id`/`execution_scope`; verifies `rf.capture-request.v1` size and BLAKE3 digest; reserves the idempotency key in MinIO (`store.reserve`) *before* touching hardware; returns `409 capture_uncertain` (`retryable: false`) if a reservation exists without a committed receipt (never re-running a physical measurement automatically); rejects overflows, read failures, and incomplete captures without committing partial IQ; uploads `rf.iq.v1` and `rf.capture.v1` (`CaptureManifest` embedding `job_id`, `execution_id`, `trace_id`, and `iq: ObjectRef`) before `store.commit`.
  - **Backends:** `hackrf`, `rtlsdr`, and deterministic `fixture` (which executes through the exact same `ProcessReceiver` child-process boundary).
- **Missing functionality:**
  - No `vrf` JSON Schema exists under `../sact/schemas/` yet, and no `NativeServiceDescriptor` is registered for `vrf`.
  - `DeviceLock` only coordinates processes sharing the **same `<state_dir>/locks` filesystem inode** (`default_value = "/tmp/vrf"`). A container with a private `/tmp/vrf`, a host CLI invocation using a different `--state-dir`, or a non-`vrf` process (`eli-device`) is not serialized unless they share the lock path or an upstream arbiter.

### 2.8 Actual State of `Nils` and `Eli`

- **`Nils` ([`../nils/nils.md`](../../nils/nils.md)):**
  - **Implemented:** Design specification only (`nils.md`); **zero Rust crates, schemas, or executable code exist in `../nils/`**.
  - **Documented intent:** Field-mission and resource coordination split into **Platform core** (mission revisions, cross-node work assignment, observation fusion, mission history, investigation follow-up planning) and **Edge core** (local mission execution, single-arbiter sensor scheduling across bounded captures and continuous sessions, deterministic reactions, and local spooling for disconnected edges). `nils.md` explicitly assigns deployment/supervision to `Valled` and names Sact `vrf` bounded capture as Prerequisite Step 1.
- **`Eli` ([`../eli/`](../../eli/)):**
  - **Implemented:** Standalone Rust workspace (`eli-router`, `eli-device`, `eli_protocol`, `eli_macros`, `eli-lab`). `eli-device` ([`../eli/crates/eli-device/src/main.rs`](../../eli/crates/eli-device/src/main.rs)) opens **RTL-SDR only** (`DeviceKindArg::Rtl` → `RtlDevice::new`; other variants `panic!`), connects to `eli-router` over a local Unix socket, processes `EdgeEvent::{SetConfig, Start, Stop, Ping, Shutdown}`, and runs continuous sweep/dwell multi-window linear-power-averaged FFT and hit detection (`ScannerRunner::run_edge_loop`, repaired per [`../eli/docs/RF-FIXES.md`](../../eli/docs/RF-FIXES.md)).
  - **Documented intent & gaps:** Intended long-term **sensor control, acquisition, and edge processing** substrate. Currently lacks HackRF support, `DeviceLock` coordination with `vrf`, `ObjectRef`/MinIO evidence commits, and Valle/Vux integration.

### 2.9 Verification Environment and Checks Executed in This Review

To keep verification claims strictly accurate:

- **Executed in this pass:**
  - `python3 scripts/check-code-maps.py`: Passed (`Checked 298 local links and 17 source landmarks; 0 errors`).
  - Host tool & cluster inspection (read-only): `kubectl get nodes` reported `smackstation Ready control-plane (v1.36.5+k3s1)`; `/usr/bin/hackrf_info`, `/usr/bin/SoapySDRUtil`, `podman`, and `docker` are installed; `rtl_test` is not in `PATH`; `/etc/udev/rules.d/` contains only `70-snap.snapd.rules` (no local SDR `udev` rule installed yet).
  - Physical USB inspection (`lsusb`): **No HackRF (`1d50:6089`) and no RTL-SDR (`0bda:2838`) receiver is currently attached to `smackstation`.**
- **Not executed in this pass:**
  - No `cargo test`, `npm test`, k3s deployments, or live SDR captures were run during this proposal-only pass. Physical RF milestones cannot be marked complete until an actual HackRF Pro or RTL-SDR Blog V4 is attached and exercised.

---

## 3. Terminology, Glossary, and Blueprint Mapping (Decision D5)

### Suitability of `Composition` as the Blueprint Implementation

Saved `Composition` ([`crates/vapi/proto/valle/v1/composer.proto`](../crates/vapi/proto/valle/v1/composer.proto)) **is** the right foundation for the **Blueprint** concept without inventing a second graph format or renaming existing wire/database tables. It already provides immutable PostgreSQL revisions (`compositions`, `composition_revisions`), optimistic concurrency (`base_revision`), layout-independent `content_digest`, capability nodes (`Symbol`), and port-to-port edges (`Link`).

To fully represent an architectural Blueprint (*components, systems, connectors, and execution policies*), `Composition` and its Valang lowering need **three targeted extensions**:

1. **Connector semantics on `Link`:** Add optional `delivery` (`direct` default, `dedupe` for feedback/idempotent loops) on `Link`, and fix `lower_with_components` to emit declared port `ContractId`s plus explicit `world.routes` (`RouteManifest`).
2. **World scope on `Composition`:** Carry explicit `scope` (`tenant` vs. `public`) rather than hardcoding `Scope::Tenant` by omission.
3. **Execution contracts on `Symbol`:** Allow optional placement pool (`run_on`, defaulting from `ComponentCatalog.default_pool`), replica policy (`fixed` / `elastic`), and invocation timeout/byte ceilings (`InvocationLimits` / Sact `request_timeout_seconds`) to lower cleanly into `SystemManifest` and `ComponentBinding`.

### How Blueprint (`Composition`) Differs from Valang's `BlueprintRef`

Valang already defines a struct named `BlueprintRef` ([`crates/valang/src/manifest.rs`](../crates/valang/src/manifest.rs), lines 39–66):

- **`valang::BlueprintRef` (`name[@version]`):** An **atomic identifier reference** naming a single capability (`uses: virgil:vextract@0.2.0`), contract (`reads: [document-pdf-v1]`), or fact schema (`annual-revenue@1.0.0`). Similarly, `BuildNodeKind::Blueprint` ([`vapi.proto`](../crates/vapi/proto/valle/v1/vapi.proto)) and `PlanSummary.blueprint_count` ([`composer.proto`](../crates/vapi/proto/valle/v1/composer.proto)) count distinct referenced capabilities, **not** whole composed pipelines.
- **Architectural Blueprint:** The **composed multi-component topology, connectors, and execution policies** authored or compiled by a Mode—implemented as a saved `Composition` revision in VAPI/Vux and lowered into a `ValangManifest` (`SystemManifest`s + `WorldManifest` + `RouteManifest`s).

### Canonical Glossary and Symbol Mapping (No Broad Renames)

Rather than churning `.proto` packages, SQL migrations, and Valang types before demonstrating packs, retain current wire/code names and enforce this exact mapping in documentation and UI labels:

| Architectural Term | Meaning | Current Code / Wire Representation | Recommendation |
| :--- | :--- | :--- | :--- |
| **Pack** | Domain bundle of capabilities, templates, schemas, and workbench views (`investigation`, `sensing-array`). | *New:* `PackDescriptor` (`valle-core`), `valle/packs/<id>/`, `vux/src/lib/packs/<id>/`. | Add minimal static descriptors; reuse VGate + `ComponentCatalog` for capability metadata. |
| **Mode** | Progressive-disclosure UX (`Intelligence`, `Mission`, `Engineering`) operating over blueprints and workspace state. | `vux` workbench views & `BuilderWorkspace` (`Engineering`). *New:* `ModeId` + mode compilers. | Compile `Intelligence` and `Mission` templates into saved `Composition` revisions inspectable in `Engineering` mode. |
| **Blueprint** | Complete composed graph of components, systems, connectors, and execution contracts. | `valle.v1.composer.Composition` (`compositions` / `composition_revisions` tables) → lowered `ValangManifest` (`world` + `system`s + `routes`). | Keep `Composition` wire/SQL names; display **"Blueprint"** in user-facing Vux labels where appropriate. |
| **Capability Reference** | Versioned or unversioned reference to one component, native service, contract, or fact type. | `valang::BlueprintRef`, `CatalogEntry.ref` (`catalog_ref`). | Keep `valang::BlueprintRef` in Rust; document explicitly that it is an atom reference, not a composed Blueprint. |
| **Component / Worker** | Executable domain unit: sandboxed Wasm guest (`Vact`) or resident native service (`Sact`). | `ComponentRelease` / `ComponentDescriptor` (Wasm) and `NativeServiceDescriptor` (Sact), both carrying `ComponentCatalog`. | Project both through VGate/VAPI into `ComposerService.GetCatalog`. |
| **Connector** | Typed port-to-port transport binding and delivery policy between systems. | `composer.Link` → Valang `RouteManifest` → `valle_core::workflow::WorkflowRoute` (`Vroster`). | Extend `Link` with `delivery`; lower to real `ContractId`s and `world.routes`. |
| **Execution Contract** | Placement, concurrency, deadline, resource, and retry/idempotency rules for a system or mission. | Valang `RuntimeLane`, `RuntimePolicy`, `run_on`; Core `InvocationLimits`; Sact `RuntimeSettings` + `RfBinding` ceilings. | Surface on `Composition` symbols and mission specs; propagate into `planner` instead of hardcoding `30s` / `16 MiB`. |

---

## 4. Reconciling RF Acquisition with Nils and Eli

### Preserving Intended Responsibilities

The previous draft reduced **Nils** to a static JSON Schema + VAPI feature flag and permanently demoted **Eli** to a non-evidence UI preview. That redefines the architecture without warrant and is **rejected here**:

- **Nils** remains the intended **field-mission and resource coordination** layer (**Platform core:** mission revisions, cross-node assignment, observation fusion, mission history; **Edge core:** local mission execution, single-arbiter resource scheduling across bounded and continuous sensor work, deterministic reflex reactions, and offline local spooling).
- **Eli** remains the intended **sensor control, acquisition, and edge processing** substrate.
- **Sact `vrf` + Vact `vact-rf`** are the **already-implemented, production-ABI bounded acquisition and replayable DSP implementations** that [`nils.md`](../../nils/nils.md) explicitly identifies as Prerequisite Step 1.

### Comparing Two Concrete Paths for Milestone 3

| Dimension | Path 1 (Recommended): Transitional `Valle + Vrf + Vact` Demo with Explicit Nils/Eli Seams | Path 2: Extract / Implement Standalone `Nils` and `Eli` Now (Reusing `Vrf` Code) |
| :--- | :--- | :--- |
| **Summary** | Use `vrf` as the bounded acquisition service and `rf-analyze` / `rf-compare` in `Vworker` for Milestone 3. Isolate mission state, deadlines, and `(rf.capture.v1, rf.iq.v1) → rf-analyze` correlation in a dedicated PostgreSQL-backed `sensing_mission` coordinator module inside `valled` shaped directly on `nils.md`'s mission contract. Migrate that module into standalone `nils` and unify `vrf` + `eli-device` in Milestone 6. | Stand up `nils-platform` and `nils-edge` daemons/protocols in `../nils/` now, and extract `vrf`'s SoapySDR backends, gain pinning, `DeviceLock`, and MinIO reservation/receipt logic into `../eli/` before Milestone 3. |
| **Engineering Effort** | **Low–Moderate:** Reuses 100% of tested `vrf`, `sact-runtime`, `vact-rf`, `Vworker`, and `Valled` plumbing; adds only configuration/catalog fixes, cancellation propagation, and a focused durable mission state machine (~600–900 LOC). | **High:** Requires standing up new multi-repo crates, RPC/auth/spool protocols, and re-hosting Sact runtime security/idempotency guarantees inside `eli` before running a single end-to-end pack workflow. |
| **Cross-Repo Dependencies** | **Contained:** `valle` + existing `sact` (`vrf`) + existing `vact` (`rf-analyze`, `rf-compare`) + `vux`. `nils` and `eli` remain unblocked for Milestone 6. | **Heavy:** Simultaneously couples 6 repositories (`valle`, `nils`, `eli`, `sact`, `vact`, `vux`) on the critical path of the first RF demonstration. |
| **Architectural Fit** | **High (when seams are enforced):** Matches both *"Reuse existing abstractions; demonstrate real packs before building an elaborate framework"* and `nils.md`'s own phased rollout, provided mission coordination is **not** buried in ephemeral VAPI handlers and Nils/Eli contracts are named explicitly. | **Premature:** Builds distributed edge-autonomy and continuous-stream machinery before bounded single-node missions, schema validation, and pack coexistence are proven. |

**Recommendation:** Choose **Path 1**, enforcing strict Nils-shaped mission coordination contracts and Eli-compatible device-ownership boundaries so Milestone 6 extracts `nils` and unifies `eli` cleanly without rewriting Vux or evidence schemas.

### Ownership Matrix: Milestone 3 vs. Intended Long-Term Architecture

| Responsibility | Milestone 3 (First Bounded RF Demonstration) | Intended Long-Term Architecture (Milestone 6+) |
| :--- | :--- | :--- |
| **Mission Coordination** *(revisions, budgets, multi-step `capture → analyze → compare` correlation, expiry)* | Durable PostgreSQL-backed **Mission Coordinator task** running in `valled` (submitted via `VAPI`, never held in ephemeral `VAPI` request memory). Pairs `(rf.capture.v1, rf.iq.v1)` from `vroster_output_catalog` into 2-input `ControlPlane::schedule` jobs for `rf-analyze`. | **Nils Platform** (mission revisions, cross-node assignment, observation fusion, history) + **Nils Edge** (local mission execution, reflex triggers, offline spooling). |
| **Device Acquisition** *(SoapySDR open, gain-stage pinning, tuning, sample readback, worker isolation)* | **Sact `vrf`** (`ProcessReceiver` + isolated `vrf capture-worker` child process with `PR_SET_PDEATHSIG` and `CancelOnDrop`), invoked by `Vworker` over `/v1/invoke`. | **Eli** (`eli-device` evolved to incorporate `vrf`'s HackRF + RTL-SDR SoapySDR backends, gain-stage pinning, hardware readback, and supervised process isolation for both bounded captures and continuous sweep/dwell streams). |
| **Resource Arbitration** *(exclusive receiver access, contention handling, priority)* | Single host-resident `vrf serve` instance (`maximum_in_flight: 1`) + shared OS advisory `DeviceLock` (`flock(LOCK_EX \| LOCK_NB)` keyed by `<driver>:<serial>`), returning `409 device_busy` on contention. | **Nils Edge** single per-node resource arbiter scheduling bounded captures and continuous Eli sessions (preempting/pausing continuous sweeps for higher-priority bounded captures), retaining `DeviceLock` as the kernel-level safety backstop. |
| **Evidence Production** *(immutable IQ, manifests, digests, DSP spectra, comparisons)* | **`vrf`** commits `rf.iq.v1` + `rf.capture.v1` + MinIO reservation/receipt; **`Vact`** (`rf-analyze`, `rf-compare` in `Vworker`) emits `rf.analysis.v1` and `rf.comparison.v1`; **`Vroster`** catalogs outputs in `vroster_output_catalog`. | **Eli** produces raw/edge-windowed sensor artifacts + hardware readback manifests into **Nils Edge** spool → **Valle** object storage; **Valle + Vact** execute replayable post-processing, indexing, and provenance linking. |
| **Cancellation** *(aborting queued or in-flight capture, reaping child, releasing receiver)* | Operator cancels via `VAPI` → PostgreSQL mission marked `Cancelling` → `valled` coordinator halts follow-up steps and signals `Vworker` → `Vworker` aborts `/v1/invoke` request → `vrf` `CancelOnDrop` `SIGKILL`s and `wait()`s `capture-worker` **before** `DeviceLock::drop` unlocks `flock`. | **Nils Platform → Nils Edge → Eli**, preempting or cancelling the active edge acquisition/stream, reaping hardware handles before releasing the arbiter lease, and recording terminal cancellation provenance. |

### Exclusive Receiver Ownership Across Concurrent Acquisition Paths

Four potential paths could touch the same SDR on a workstation or edge host: (1) deployed `vrf serve`, (2) operator CLI `vrf discover` / `vrf capture` or `valagent-rf`'s `LocalVrfCapture`, (3) a replacement service instance during deployment rollout, and (4) prototype `eli-device`. Exclusive ownership is enforced as follows:

1. **Shared host lock directory across all `vrf` paths (1, 2, 3):** Configure `vrf serve`, `LocalVrfCapture`, and operator `vrf` commands to use the **same persistent host lock directory** `/var/lib/valle/vrf-state` (instead of ephemeral `/tmp/vrf`). Because `DeviceLock` hashes `<driver>:<serial>` (`hackrf:<serial>` or `rtlsdr:<serial>`), never unlinks the lockfile inode, passes the descriptor across `fork`/`exec` with `PR_SET_PDEATHSIG`, and unlocks only after child reap, kernel `flock` prevents concurrent access across any combination of `vrf serve`, `vrf discover`, `vrf capture`, and `LocalVrfCapture`, failing contenders cleanly with `409 device_busy`.
2. **Single-owner service lifecycle (path 3):** Run at most one `vrf serve` instance per host (`maximum_in_flight: 1`; `Recreate` if containerized, systemd single-unit restart on host) so readiness probes and rollouts never overlap two service instances on one USB receiver.
3. **Prototype `eli-device` exclusion until unified (path 4):** `eli-device` currently calls `RtlDevice::new` without acquiring `DeviceLock`. In Milestone 3, `eli-device` is **not** started against any receiver serial configured in `vrf`. When `eli-device` is integrated for live preview/continuous sweep (Milestone 6), it must acquire the same `<driver>:<serial>` lock (or run exclusively behind Nils Edge's single arbiter) before opening `librtlsdr`/SoapySDR.

---

## 5. Revised Architecture and Decisions D2–D4

### 5.1 Pack Location, Repository Boundaries, and Dependency Direction (Decision D2)

Domain implementations already live in dedicated sibling repositories (`sact`, `vact`, `valagent`, `vux`, `eli`, `nils`). Moving Sact services, Vact Wasm guests, or Vux Svelte panes into `valle/packs/` would break repository boundaries and duplicate build toolchains. Instead, each responsibility sits in one of four explicit layers:

1. **Registration Interfaces (Platform Core — Zero Pack Imports):**
   - Backend: `crates/core/src/packs.rs` (`[N]`, alongside [`components.rs`](../crates/core/src/components.rs) and [`services.rs`](../crates/core/src/services.rs)) defines pure data types: `PackDescriptor`, `CapabilityRequirement` (`ComponentId`/`ServiceId` + version range), `BlueprintTemplate`, and `ModeProfile`. Reuses existing `ComponentCatalog`, `ComponentRelease`, and `NativeServiceDescriptor`.
   - Frontend: `vux/src/lib/workbench/pack-api.ts` (`[N]`) defines `WorkbenchPackContribution` (modes, resource pane renderers, template launchers, citation anchor resolvers).
2. **Declarative Pack Assets (`valle/packs/<pack-id>/`):**
   - Versioned `pack.json` manifest, canonical Blueprint templates (`templates/*.json` / `*.val`), and mode parameter schemas. **Never** copies `ComponentCatalog` ports or Sact `configuration_schema` bodies—references capabilities by canonical `(id, version)` resolved from `VGate`.
3. **Domain Implementation Code (Sibling Repositories & Pack UI Modules):**
   - Backend workers/services stay in `sact` (`vextract`, `vprose`, `vfetch`, `vrf`), `vact` (`rf-analyze`, `rf-compare`), `valagent` (`valagent-core`, `valagent-rf`), and later `nils` / `eli`.
   - Domain workbench views live under `vux/src/lib/packs/investigation/` and `vux/src/lib/packs/sensing-array/`.
4. **Application Assembly Layer (Top-Level Binaries & App Root):**
   - `crates/vapi` (`pack_assembly.rs` wired in `server.rs`), `crates/valled` (`main.rs`), and `vux/src/lib/packs/index.ts` statically register the compiled packs into the runtime catalog and workbench at startup.

#### Exact Dependency Direction

```text
  ┌─────────────────────────────────────────────────────────────────┐
  │ Application Assembly Layer                                      │
  │   valle/crates/vapi/src/server.rs                               │
  │   valle/crates/valled/src/main.rs                               │
  │   vux/src/lib/packs/index.ts                                    │
  └───────────────┬─────────────────────────────────┬───────────────┘
                  │ imports & registers             │ imports & configures
                  ▼                                 ▼
  ┌───────────────────────────────┐ ┌───────────────────────────────┐
  │ Packs & Domain Implementations│ │ Core Runtime Libraries        │
  │   valle/packs/{investigation, │ │   valang, valled (lib),       │
  │     sensing-array}            │ │   vworker, vroster, vgate,    │
  │   sact, vact, valagent,       │ │   vux workbench shell         │
  │   nils, eli, vux/lib/packs/*  │ │                               │
  └───────────────┬───────────────┘ └───────────────┬───────────────┘
                  │ depends on                      │ depends on
                  └────────────────┬────────────────┘
                                   ▼
                  ┌─────────────────────────────────┐
                  │ Registration & Core Interfaces  │
                  │   valle-core (components,       │
                  │     services, plans, packs)     │
                  │   vux/lib/workbench/pack-api.ts │
                  └─────────────────────────────────┘
```

- `valle-core`, `valang`, `vworker`, `vroster`, and `vgate` **never** import any pack.
- Packs **never** import each other; cross-pack provenance (Milestone 5) flows through shared `EvidenceAnchor` / `ObjectRef` contracts in `valle-core`.
- Only the top-level **application assembly** layer links Core and Packs together.

#### Proposed Directory Tree (`[E]` Existing, `[M]` Modified, `[N]` New)

```text
flatfoot-intelligence/
├── valle/
│   ├── Cargo.toml                                        [M] add packs crate + jsonschema (no default features)
│   ├── packs/                                            [N] declarative pack manifests, templates & mode compilers
│   │   ├── Cargo.toml                                    [N] valle-packs library (depends only on valle-core, valang)
│   │   ├── src/lib.rs                                    [N] static loader + template/mode compilation into Composition
│   │   ├── investigation/
│   │   │   ├── pack.json                                 [N] Investigation Pack descriptor & capability refs
│   │   │   └── templates/
│   │   │       ├── document-intake.composition.json      [N] vextract -> vprose (+ optional review) blueprint
│   │   │       └── web-preserve.composition.json         [N] vfetch -> vextract -> vprose blueprint
│   │   └── sensing-array/
│   │       ├── pack.json                                 [N] Sensing Array Pack descriptor & capability refs
│   │       └── templates/
│   │           ├── rf-bounded-capture.composition.json   [N] vrf + rf-analyze (+ optional rf-compare) blueprint
│   │           └── rf-mission-mode.schema.json           [N] Mission Mode bounded RF input schema
│   └── crates/
│       ├── core/src/
│       │   ├── components.rs                             [M] add Integer / Object / Array-aware ConfigurationKind metadata
│       │   ├── services.rs                               [M] add NativeServicePlacement (Sidecar vs ExternalHost)
│       │   ├── plans.rs                                  [E] ComponentBinding & InvocationLimits
│       │   ├── evidence.rs                               [N] EvidenceAnchor (DocumentSpanAnchor, RfObservationAnchor), ExtractionOrigin
│       │   └── packs.rs                                  [N] PackDescriptor, BlueprintTemplate, ModeProfile interfaces
│       ├── valang/src/
│       │   ├── valang.pest                               [M] add finite decimal literal rule before number/plain_ident
│       │   ├── value.rs                                  [M] add Value::Float(FiniteF64)
│       │   ├── manifest.rs                               [M] add ConfigValue::Float(FiniteF64) preserving Eq & digests
│       │   └── compiler.rs                               [M] lower Value::Float -> ConfigValue::Float
│       ├── vgate/src/
│       │   ├── routes.rs                                 [M] add /v1/native-service-releases & unified catalog map
│       │   └── store.rs                                  [M] persist signed NativeServiceDescriptor releases
│       ├── vapi/
│       │   ├── proto/valle/v1/composer.proto             [M] Link.delivery, Composition.scope, Symbol execution policy, pack/mode RPCs
│       │   ├── proto/valle/v1/vapi.proto                 [M] mission/execution status, cancellation, findings/claims RPCs
│       │   └── src/
│       │       ├── server.rs                             [M] application assembly registering valle-packs
│       │       ├── catalog.rs                            [M] project native services + preserve Object defaults
│       │       └── services/
│       │           ├── compose/lower.rs                  [M] emit real port ContractIds, world.scope, world.routes, runtime policy
│       │           ├── compose/aux.rs                    [M] recursive lossless settings rendering, verbatim keys, hard errors
│       │           ├── compose/validation/               [M] Draft 2020-12 JSON Schema validation before plan/deploy
│       │           ├── execution.rs                      [M] generalized upload/schedule, status query/watch, cancel request
│       │           └── missions.rs                       [N] Mission Mode compilation + PostgreSQL mission inbox submission
│       ├── valled/
│       │   ├── migrations/0021_missions_and_findings.sql [N] durable missions, job_executions, observations/claims/hypotheses
│       │   └── src/
│       │       ├── daemon/mod.rs                         [M] wire durable mission coordinator & cancel relay alongside VDaemon
│       │       ├── missions/mod.rs                       [N] Nils-shaped mission state machine & 2-input rf-analyze correlation
│       │       └── deploy/
│       │           ├── planner/mod.rs                    [M] fetch & validate configuration_schema; propagate timeouts/limits
│       │           └── kubernetes.rs                     [M] skip sidecar container when NativeServicePlacement::ExternalHost
│       ├── vworker/src/
│       │   ├── runner/service.rs                         [M] subscribe to job cancellation signal & abort in-flight /v1/invoke
│       │   └── adapters/native_service.rs                [M] allow descriptor-pinned ExternalHost endpoint with auth
│       └── vroster/src/                                  [E] single-output workflow routing + vroster_output_catalog
├── sact/
│   ├── schemas/
│   │   ├── vextract-0.2.0.config.schema.json             [E] Draft 2020-12 schema
│   │   ├── vprose-0.2.0.config.schema.json               [E] Draft 2020-12 schema
│   │   └── vrf-0.1.0.config.schema.json                  [N] Draft 2020-12 schema matching vrf::config::RfConfig
│   └── services/rust/
│       ├── vextract/                                     [E] PDF text extraction native service
│       ├── vprose/                                       [E] deterministic + spaCy mention extraction native service
│       ├── vfetch/                                       [E] bounded HTTP preservation native service
│       └── vrf/                                          [E] bounded SDR capture native service (HackRF, RTL-SDR, fixture)
├── vact/
│   ├── catalog/{rf-analyze,rf-compare}.json              [E] signed component catalog metadata
│   └── functions/{rf-analyze,rf-compare}/                [E] production-ABI Wasm DSP & baseline comparison components
├── valagent/
│   └── crates/
│       ├── valagent-core/src/review.rs                   [E] bounded single-pass evidence review with quote verification
│       └── valagent-rf/                                  [E] RF policy/toolset (future consumer of Valle execution API)
├── vux/
│   └── src/lib/
│       ├── builder/{model.ts,SettingFields.svelte}       [M] widen SettingValue to JsonValue; preserve structured settings round-trip
│       ├── workbench/
│       │   ├── pack-api.ts                               [N] mode & view registration contract
│       │   └── components/TabContentView.svelte          [M] delegate pack tab kinds via pack registry alongside core tabs
│       └── packs/
│           ├── index.ts                                  [N] UI application assembly loading both packs
│           ├── investigation/                            [N] Intelligence Mode, Claim/Hypothesis review, PDF span anchors
│           └── sensing-array/                            [N] Mission Mode RF launcher, spectrum/hit viewer, capture provenance
├── nils/
│   └── nils.md                                           [E] target Platform + Edge coordination spec (extracted in Milestone 6)
└── eli/
    └── crates/{eli-router,eli-device,eli_protocol}/      [E] edge scanner prototype (unified under Nils Edge in Milestone 6)
```

### 5.2 Mission Compilation, Validation, Submission, Coordination, and Execution Placement (Decision D3)

Running mission coordination inside `VAPI` request handlers would lose active missions, multi-step dispatches, and timeout enforcement whenever `VAPI` restarts. The five responsibilities are separated across processes as follows:

| Stage | Owning Process | Responsibility & Rationale |
| :--- | :--- | :--- |
| **1. Compilation** | **`VAPI`** (`valle-packs` compiler) | Stateless, deterministic translation of Mode inputs (e.g., Mission Mode RF parameters or Intelligence Mode intake template) into an immutable `Composition` revision (inspectable in Engineering Mode) and lowered Valang source. |
| **2. Validation** | **`VAPI`** (pre-submit) **+ `Valled`** (authoritative gate) | `VAPI` validates port contracts, cycle/cardinality rules, RF policy bounds, and Draft 2020-12 `configuration_schema` for instant UI diagnostics. `Valled` re-validates signed releases, contract subsetting, and `configuration_schema` before staging pods/services so supply-chain/schema invariants never rely on `VAPI` alone. |
| **3. Submission** | **`VAPI` → PostgreSQL Inbox** | Writes immutable `Composition` revisions (`composition_revisions`), deployment submissions (`submissions`), and bounded mission records (`missions`) atomically with client `idempotency_key`s. |
| **4. Coordination** | **`Valled` daemon** (Milestone 3 `missions` loop → **Nils** in Milestone 6) | Polls durable PostgreSQL mission state (`Created → Deploying → Capturing → Analyzing → Completed \| Cancelled \| Expired \| Failed`), enforces mission deadlines and budgets, reads committed `(rf.capture.v1, rf.iq.v1)` pairs from `vroster_output_catalog`, schedules 2-input `rf-analyze` / `rf-compare` jobs via `ControlPlane::schedule`, and drives cancellation. |
| **5. Runtime Execution** | **`Vworker` + Sact (`vrf`, `vextract`, `vprose`, `vfetch`) + Vact Wasm + `Vroster`** | `Vworker` runs Wasm guests under fuel/memory/timeout limits and invokes native services over authenticated HTTP; `vrf` isolates SDR drivers in `capture-worker`; `Vroster` routes single-input pipelines and indexes committed outputs. |

#### Behavior Under Disconnects, Restarts, Crashes, and Hardware Loss

1. **Vux disconnects (window closed / network drop):** No effect on running deployments or missions. All blueprint revisions, deployment plans, and mission state machines reside in PostgreSQL. Re-opening Vux queries current mission state and committed `ObjectRef`s by `mission_id` / `execution_id`.
2. **VAPI restarts:** No loss of drafts, submissions, or active missions (`VAPI_DATABASE_URL` required outside ephemeral tests). Because `valled`—not `VAPI`—drives the mission state machine, an in-flight `vrf` capture still triggers `rf-analyze` and completes or expires on schedule while `VAPI` is down. Client retries with the same `idempotency_key` return the existing submission/mission.
3. **Worker crashes (`capture-worker`, `vrf`, or `Vworker`):**
   - *`vrf capture-worker` crash:* Parent `vrf` reaps nonzero exit, removes `WorkDir`, unlocks `DeviceLock`, and returns `422 acquisition_failed` (`retryable: false`). MinIO reservation remains uncommitted, preventing automatic physical re-capture.
   - *`vrf` service crash:* Kernel `PR_SET_PDEATHSIG` immediately `SIGKILL`s `capture-worker`, closing the inherited lock descriptor and freeing `flock`. `Vworker` records `ComponentFailed`; systemd/Kubernetes restarts `vrf`.
   - *`Vworker` crash mid-capture:* Closing the TCP socket drops `vrf`'s axum handler future, firing `CancelOnDrop` to `SIGKILL` and reap `capture-worker` and unlock `DeviceLock`. `DeadlineMonitor` marks the dead worker instance `Failed`. When a replacement `Vworker` receives the un-ACKed JetStream message with the same `idempotency_key`, `vrf` detects the uncommitted MinIO reservation and returns `409 capture_uncertain` (`retryable: false`), moving the mission deterministically to `Failed (capture_uncertain)` rather than silently repeating a physical RF observation. Side-effect-free Wasm jobs (`rf-analyze`, `rf-compare`) safely recompute on redelivery.
4. **Connectivity to acquisition hardware is lost (USB unplugged / receiver wedged):**
   - Active capture fails stream readback or hits `ProcessReceiver` timeout, kills/reaps `capture-worker`, commits **no** partial IQ, and fails the mission with `acquisition_failed` or `operation_timeout`.
   - Periodic `ReadinessProbe` (`vrf probe`) fails `readiness_failure_threshold` times; `sact-runtime` sets `backends_healthy = false` (`503` on `/health/ready`) without crash-looping, and automatically restores readiness once the receiver is re-attached at the configured serial.

#### Build Features vs. Multi-Pack Workspace Loading

Cargo features (such as `vrf`'s `sdr` feature for building fixture-only binaries on CI hosts without `libsoapysdr`) control **native library linkage at compile time only**. Standard builds link and register **both** `investigation` and `sensing-array` packs simultaneously; pack availability in a workspace is controlled by configuration and catalog policy, never by mutually exclusive binary builds.

### 5.3 USB Access, Deployment, and Exclusive Device Ownership (Decision D4)

A custom Kubernetes device plugin is **not** a prerequisite. Inspecting [`crates/valled/src/deploy/kubernetes.rs`](../crates/valled/src/deploy/kubernetes.rs) and [`crates/vworker/src/adapters/native_service.rs`](../crates/vworker/src/adapters/native_service.rs) reveals two concrete constraints on Linux k3s:

1. `valled::deploy::kubernetes` renders every native service as an unprivileged pod sidecar (`runAsNonRoot: true`, `allowPrivilegeEscalation: false`, `capabilities.drop: ["ALL"]`, `RollingUpdate`).
2. On Linux containerd/`runc` (k3s), bind-mounting `/dev/bus/usb` via `hostPath` into an unprivileged pod **still fails `open()` with `EPERM`** because the default cgroup v2 device controller blocks `char 189:*` USB device nodes unless granted by `privileged: true`, a CRI device plugin, or custom containerd runtime rules—and unplugging/re-plugging a USB receiver assigns a new `/dev/bus/usb/<bus>/<dev>` device number.
3. Meanwhile, `NativeServiceClient::validate_base_url` (`native_service.rs`) currently enforces pod-local loopback (`127.0.0.1` / `localhost` / `[::1]`), while [`../sact/services/rust/vrf/README.md`](../../sact/services/rust/vrf/README.md) explicitly designates a local process on the receiver machine as the first deployment target and warns against broadly privileged containers.

#### Comparing the Smallest Viable Options for Milestone 3

| Option | Mechanism | Pros | Cons / Risks |
| :--- | :--- | :--- | :--- |
| **D4-A (Recommended): Host-Resident `vrf serve` + `ExternalHost` Native Service Placement** | Run `vrf serve` as a non-root systemd service on the receiver host (`smackstation`) with `--state-dir /var/lib/valle/vrf-state`. Add `NativeServicePlacement::ExternalHost { endpoint }` to `NativeServiceDescriptor` so `kubernetes.rs` omits the sidecar container for `vrf` and `NativeServiceClient` permits calling the descriptor-pinned host endpoint using Sact's existing bearer token + deployment/space header auth. | Zero `privileged: true` pods; zero K8s device plugins; zero containerd cgroup surgery; survives USB unplug/replug re-enumeration natively; shares `/var/lib/valle/vrf-state` lock directly with host CLI tools; matches `vrf/README.md` and future **Nils Edge / Eli** host daemons. | Requires ~60 LOC in `services.rs`, `kubernetes.rs`, and `native_service.rs` to permit descriptor-pinned external endpoints alongside default loopback sidecars. |
| **D4-B: In-Pod k3s Sidecar with Containerd Device-Cgroup Rule + `hostPath`** | Keep `vrf` as a `127.0.0.1` sidecar in k3s (`replicas: 1`, `strategy: Recreate`, `nodeSelector`), mount `/dev/bus/usb` and `/var/lib/valle/vrf-state` via `hostPath`, and configure k3s containerd OCI spec to allow `c 189:* rwm` for the SDR group without full `privileged: true`. | Zero changes to `NativeServiceClient` loopback check. | Requires host containerd runtime customization on k3s; exposes all USB bus nodes (`189:*`) to the container cgroup; `RollingUpdate` vs `Recreate` mistakes can race device opens. |
| **D4-C: Generic / Custom Kubernetes Device Plugin** | Deploy a kubelet device plugin daemonset advertising `valle.io/sdr` resources via CRI. | Native K8s scheduler resource accounting for multi-node clusters later. | Unnecessary cluster infrastructure for single-node k3s; poor fit for USB bus re-numbering on hotplug; still does not serialize host CLI or non-K8s processes. Deferred. |

#### Deployment-Level Access vs. Application-Level Ownership

- **Deployment-level access** (`udev` group permissions, systemd unit or K8s `Recreate` strategy) only grants OS permission to open USB device nodes and prevents two replicas of the *same* Deployment from overlapping during rollout. A stop-then-start rollout **alone** does not prevent a second Valle world, a host `vrf discover`/`capture` command, or `eli-device` from opening the receiver concurrently.
- **Application-level exclusive ownership** requires one shared lock/arbiter per `<driver>:<serial>` across **all** acquisition paths: under **D4-A**, a single host `vrf serve` (`maximum_in_flight: 1`) plus `DeviceLock` in `/var/lib/valle/vrf-state` serializes multiple Valle deployments and host `vrf` CLI invocations alike.

#### Required Host Permissions (Deferred to Implementation Step)

No host or cluster configuration is modified in this pass. During Milestone 3 implementation on the receiver host:

1. **System group & state directory:** Create dedicated group `valle-sdr` and `/var/lib/valle/vrf-state` (`0770`, `root:valle-sdr`).
2. **Scoped `udev` rule (`/etc/udev/rules.d/60-valle-sdr.rules`):**
   - HackRF One / HackRF Pro: `SUBSYSTEM=="usb", ATTR{idVendor}=="1d50", ATTR{idProduct}=="6089", MODE="0660", GROUP="valle-sdr"`
   - RTL-SDR Blog V4: `SUBSYSTEM=="usb", ATTR{idVendor}=="0bda", ATTR{idProduct}=="2838", MODE="0660", GROUP="valle-sdr"`
3. **Kernel DVB-T driver blacklist for RTL-SDR V4 (`/etc/modprobe.d/blacklist-valle-rtlsdr.conf`):** Blacklist `dvb_usb_rtl28xxu`, `rtl2832`, and `rtl2830` so the Linux kernel does not claim the RTL2832U interface before SoapyRTLSDR can open it.

---

## 6. Prerequisite: Configuration Correctness and Schema Validation

Configuration correctness is a **hard prerequisite (Milestone 2)** before either pack workflow can rely on composed or mode-generated blueprints.

### 6.1 End-to-End Preservation and Error Contract

Every supported JSON configuration value must survive **Catalog Default → Vux Load/Edit/Save → VAPI Validation → Valang Lowering → Valang Parsing/Compilation → Valled `service.json` / `ComponentBinding`** without silent mutation or deletion:

| Value / Construct | Required Behavior Across Vux, VAPI, Valang, and Valled |
| :--- | :--- |
| **Setting keys (`snake_case`, `-`, `.`)** | **Remove `slug()` from `aux.rs::settings_block`.** Emit valid Valang `identifier` keys (`[A-Za-z0-9_.-]+`) verbatim so `fft_size`, `minimum_snr_db`, `space_id`, and `sample_rates_hz` are preserved byte-for-byte. Reject keys containing characters outside Valang's identifier/quoted-key grammar with an explicit `invalid_setting_key` error. |
| **Integers (`i64`)** | Preserve exact signed integers. When arriving via `prost_types::Value::NumberValue(f64)` for an integer field, require `n.fract() == 0.0` and `\|n\| <= 9_007_199_254_740_991` (`2^53 - 1`) so `f64 → i64` never silently rounds an imprecise integer; otherwise return `invalid_setting_value`. |
| **Fractional numbers (`FiniteF64`)** | Add `FiniteF64` (rejects `NaN`/`±Inf`, normalizes `-0.0` to `+0.0`, implements `PartialEq + Eq` over canonical IEEE-754 bits) to `valang::Value::Float` and `valang::ConfigValue::Float(FiniteF64)` (`#[serde(untagged)]` placed *after* `Int(i64)` so integer JSON tokens stay `Int`). In `valang.pest`, add `float = @{ "-"? ~ ASCII_DIGIT+ ~ "." ~ ASCII_DIGIT+ ~ value_boundary }` **before** `number` and `plain_ident`: `12.5` parses as `Float`, while multi-dot semver tokens (`1.0.0`, `0.2.0`) still fail `value_boundary` after the first dot-segment and continue parsing as `plain_ident` without changing existing `.val` manifest digests! |
| **Nested objects (`{ ... }`)** | Convert `serde_json::Value::Object` to `Kind::StructValue` in `catalog.rs::json_to_prost_value` (fixing lost object defaults). Recursively render `Kind::StructValue` as `{ key: value, ... }` in `aux.rs` into `ConfigValue::Object` and `service.json`. Widen Vux `SettingValue` in `model.ts` to recursive `JsonValue` so nested maps compiled by Modes survive Engineering Mode inspection/saving untouched. |
| **Arrays (`[ ... ]`)** | Recursively render `Kind::ListValue` for strings, integers, floats, booleans, nested objects, and **empty lists `[]`** (removing the string-only `filter_map` and `if items.is_empty() { continue; }` drop in `aux.rs`). |
| **Empty strings (`""`)** | Emit `""` as a quoted Valang string literal when present in `settings` rather than dropping blank strings in `aux.rs`; let `required` / `minLength` schema rules reject invalid blanks explicitly. |
| **Defaults & unset fields** | Keep Vux's rule (`symbolFromCatalog` in `model.ts`): populate `symbol.settings` only when the catalog declares a non-null `default_value`; never invent `0`, `false`, or `""` for unset optional/required fields. |
| **Unsupported values (`null`, `NaN`, `±Inf`)** | Return a structured error (`UnsupportedSettingValue { symbol_id, json_path, reason }`) surfaced as a blocking `Diagnostic` in `ValidateComposition`, `PlanComposition`, and `DeployComposition`—**zero silent `continue` branches remain in `aux.rs`**. |
| **Existing `.val` compatibility** | Regression-test [`ch-robinson.val`](../crates/valled/examples/ch-robinson/ch-robinson.val), [`.local-k3s/sact-services/sact-services.val`](../.local-k3s/sact-services/sact-services.val), `newageb.val`, `client-valang.val`, and pinned world/manifest digests in [`crates/valang/tests/compiler.rs`](../crates/valang/tests/compiler.rs). |

### 6.2 Mandatory Pre-Deployment JSON Schema Validation & Dependency Procedure

- **Existing schema requirements:** Sact schemas (`vextract-0.2.0.config.schema.json`, `vprose-0.2.0.config.schema.json`, and upcoming `vrf-0.1.0.config.schema.json`) target **JSON Schema Draft 2020-12** (`https://json-schema.org/draft/2020-12/schema`) and use `additionalProperties` (boolean and subschema), `anyOf`, `required`, `const`, `enum`, `minProperties`, `minLength`/`maxLength`, and `minimum`/`maximum`.
- **Selected library:** Add the Rust `jsonschema` crate to `valle` (`crates/vapi` and `crates/valled`) with **`default-features = false`** (disabling `resolve-http` / `resolve-file` so remote `$ref` network calls are impossible by construction, avoiding OpenSSL/curl build coupling alongside [`.cargo/config.toml`](../.cargo/config.toml)'s `OPENSSL_NO_VENDOR = "1"`).
- **Two-stage enforcement (never bypassed):**
  1. **`VAPI` (`ValidateComposition` / `PlanComposition` / `DeployComposition`):** Assembles the exact candidate `service.json` (or component config object) and validates it against the digest-verified `configuration_schema`, mapping schema instance paths (`/bindings/hackrf_lab/sample_rates_hz/0`) to field-anchored `Diagnostic`s.
  2. **`Valled` (`planner::attach_native_services` / `Deployer::deploy`):** Fetches `descriptor.configuration_schema` from `ObjectStore`, verifies its SHA-256/BLAKE3 `ObjectRef` digest, compiles the Draft 2020-12 validator, and validates the rendered `service.json` before staging any workload. Missing, tampered, or invalid schemas/configs **fail deployment closed**.
- **Repository dependency & offline build procedure:**
  - All workspace scripts (`scripts/composer-dev.sh`, `scripts/local-investigation.sh`, `docs/k3s-pipeline.md`) build with `cargo build --locked` / `cargo test --locked`.
  - When adding `jsonschema` during Milestone 2 on a network-enabled workstation: declare `jsonschema = { version = "...", default-features = false }` in `Cargo.toml`, run `cargo fetch --locked` and `cargo test --locked`, commit the updated `Cargo.lock`, and refresh local container/vendor caches from that locked graph. Validation is **never** skipped or feature-gated off to preserve an un-updated offline cache.

---

## 7. End-to-End Workflows

### 7.1 Bounded RF Sensing Mission Workflow (Sensing Array Pack)

```text
Vux Mission Mode (RF form: receiver alias, center(s) Hz, sample rate, samples, FFT/SNR, deadline, optional baseline)
  │
  ├─▶ 1. Compile & Inspect (VAPI + valle-packs):
  │     Compiles Mission Mode parameters into a saved Blueprint (`Composition` revision)
  │     containing `vrf` + `rf-analyze` (+ `rf-compare` if baseline selected).
  │     Validates against `vrf-0.1.0.config.schema.json` & `rf-analyze` catalog schema.
  │     Blueprint is immediately inspectable/editable in Vux Engineering Mode.
  │
  ├─▶ 2. Deploy World if Needed (VAPI -> Valled):
  │     Submits lowered Valang world (`scope: public` or tenant); Valled stages `Vworker`
  │     for the `rf` pool and verifies host-resident `vrf serve` readiness (`/health/ready`).
  │
  ├─▶ 3. Submit Bounded Mission (VAPI -> PostgreSQL `missions` inbox):
  │     Uploads immutable `rf.capture-request.v1` JSON to MinIO (`rf-evidence`), verifies
  │     BLAKE3 digest, and inserts durable `mission` row (`state = Capturing`, `deadline_at`,
  │     `idempotency_key`). Survives Vux disconnect and VAPI restart.
  │
  ├─▶ 4. Bounded Acquisition (`valled` coordinator -> `Vworker` -> `vrf` -> `capture-worker`):
  │     `valled` schedules `vrf` job via `ControlPlane::schedule`.
  │     `Vworker` calls host `vrf` `/v1/invoke` with bounded deadline.
  │     `vrf` reserves idempotency key in MinIO, acquires `/var/lib/valle/vrf-state` `DeviceLock`
  │     (`flock` on `<driver>:<serial>`), spawns isolated `vrf capture-worker` (`PR_SET_PDEATHSIG`),
  │     pins all gain stages, reads CF32 IQ, uploads `rf.iq.v1` + `rf.capture.v1` (`CaptureManifest`
  │     with hardware readback + `job_id`/`execution_id`/`trace_id`), commits receipt, and unlocks
  │     `DeviceLock` after child reap. `Vroster` records outputs in `vroster_output_catalog`.
  │
  ├─▶ 5. Replayable DSP & Comparison (`valled` coordinator -> `Vworker` Wasm):
  │     Coordinator observes committed segment `(rf.capture.v1, rf.iq.v1)` pairs in
  │     `vroster_output_catalog` and schedules 2-input `rf-analyze` job(s) via `ControlPlane::schedule`.
  │     `rf-analyze` verifies IQ BLAKE3 digest against `CaptureManifest`, computes Hann-windowed
  │     mean-removed linear-averaged spectrum & relative peaks, and emits `rf.analysis.v1`.
  │     If a baseline `rf.analysis.v1` was pinned, coordinator schedules 2-input `rf-compare`
  │     (`current`, `baseline`) -> `rf.comparison.v1`, then marks mission `Completed`.
  │
  └─▶ 6. Vux Inspection & Cancellation Path:
        Vux renders averaged spectrum (`XYPaneView`), detector hits (labeled as relative bin
        maxima, not transmitter IDs), hardware readback, and digest-verified `ObjectRef` lineage.
        If cancelled or timed out mid-capture: `valled` marks mission `Cancelling`/`Expired` ->
        `Vworker` aborts `/v1/invoke` -> `vrf` `CancelOnDrop` `SIGKILL`s & reaps `capture-worker`
        before unlocking `DeviceLock` -> zero partial IQ committed.
```

### 7.2 Document Investigation Workflow (Investigation Pack)

```text
Vux Intelligence Mode (Intake template: PDF filing or URL target + extraction pattern set + optional review question)
  │
  ├─▶ 1. Compile & Deploy Blueprint (VAPI -> Valang -> Valled -> Vroster):
  │     Instantiates `document-intake` Blueprint (`vextract` -> `vprose` with explicit
  │     `world.routes: [{ from: vextract, to: vprose, contract: document-text-v1, delivery: direct }]`).
  │     Validates `vextract` & `vprose` configs against `sact/schemas/*.schema.json` before actuation.
  │     Inspectable in Engineering Mode as the exact same `Composition`.
  │
  ├─▶ 2. Preserve Source Evidence (VAPI -> MinIO + PostgreSQL):
  │     Uploads source PDF (`document-pdf-v1`)—or runs `vfetch` to preserve a website snapshot
  │     with response metadata—into immutable object storage with verified SHA-256/BLAKE3 `ObjectRef`
  │     and schedules initial job via `ControlPlane::schedule`.
  │
  ├─▶ 3. Deterministic Extraction Pipeline (`Vworker` + `vextract` -> `Vroster` -> `Vworker` + `vprose`):
  │     `vextract` extracts layout-preserved page text (`document-text-v1`).
  │     `Vroster` durably records receipt in `vroster_workflow_receipts`, indexes output in
  │     `vroster_output_catalog`, and dispatches `vprose` via `vroster_workflow_outbox`.
  │     `vprose` emits `prose-observations-v1` containing exact page numbers, Unicode code-point
  │     offsets, rule/model method provenance, and unreviewed mention spans.
  │
  ├─▶ 4. Optional Bounded AI Review (`valagent-core::review`):
  │     If requested on selected candidate claims + `EvidenceRef`s, runs single-turn tool-free
  │     `valagent_core::review::review`, verifying exact substring `Citation` quotes against
  │     digest-checked evidence bytes and stamping `ExtractionOrigin` (`RolePin`, `ModelInfo`,
  │     `TokenUsage`, `Verdict::{Supported, Contradicted, Unresolved}`, `human_review_required: true`).
  │
  └─▶ 5. Epistemically Separated Analyst Review & Cross-Pack Citation (Vux):
        Vux persists and displays three distinct epistemic tiers:
          (a) **Machine Observation:** Span `T` appears at PDF page `P` code-points `S..E` (or RF peak at `f_Hz`).
          (b) **Attributed Source Claim:** Document `D` asserts proposition `X` (attributed to the source, NOT established as true).
          (c) **Reviewed Finding / Hypothesis:** Analyst assessment linking supporting/contradicting `EvidenceAnchor`s
              (both `DocumentSpanAnchor` and `RfObservationAnchor` in Milestone 5) with explicit reviewer identity and rationale.
```

---

## 8. Summary of Recommended Decisions

| ID | Topic | Recommended Decision | Brief Rationale |
| :--- | :--- | :--- | :--- |
| **D1** | RF Architecture Path | **Path 1:** Transitional `Valle + Vrf + Vact` demo in Milestone 3 with a durable PostgreSQL `valled` mission coordinator shaped on `nils.md`; extract `nils` & unify `eli` in Milestone 6. | Reuses tested `vrf` + `vact-rf` immediately while preserving Nils (coordination/arbitration) and Eli (sensor control/edge DSP) long-term roles. |
| **D2** | Pack Location & Dependencies | Declarative manifests/templates in `valle/packs/<id>/`, domain workers in `sact`/`vact`/`valagent`, domain views in `vux/src/lib/packs/<id>/`, interfaces in `valle-core`, static wiring in `vapi`/`valled`/`vux` assembly. | Respects sibling repo boundaries, keeps `valle-core` free of pack imports, and avoids dynamic plugin ceremony or duplicate catalogs. |
| **D3** | Compiler & Coordinator Placement | Stateless Mode→Blueprint compilation & pre-validation in `VAPI`; authoritative schema/release gate + durable mission state machine in `Valled` + PostgreSQL; execution in `Vworker` + `Sact`/`Vact` + `Vroster`. | Survives Vux disconnects and `VAPI` restarts; bridges `Vroster`'s single-output routing with `rf-analyze`'s 2-input `(capture, iq)` contract. |
| **D4** | USB & Deployment | **Option D4-A:** Host-resident `vrf serve` (`systemd` + `valle-sdr` udev group + `/var/lib/valle/vrf-state` `DeviceLock`) invoked via `NativeServicePlacement::ExternalHost` from `Vworker`. | Avoids `privileged: true` pods, Linux containerd cgroup v2 `EPERM` on `/dev/bus/usb`, and K8s device plugins; shares `flock` with host CLI tools. |
| **D5** | Terminology | Keep `Composition` wire/SQL names as the Blueprint implementation (adding `Link.delivery`, `Composition.scope`, and `Symbol` execution policy); keep `valang::BlueprintRef` for atom references; publish canonical glossary. | Achieves full Blueprint semantics with zero destructive rename churn across `.proto`, SQL, and Valang. |
| **D6** | Configuration & Schema Prerequisite | Add `FiniteF64` to Valang, recursive lossless value rendering & verbatim keys in `aux.rs`, recursive `JsonValue` preservation in Vux, and mandatory offline Draft 2020-12 `jsonschema` (`default-features = false`) checks in `VAPI` and `Valled`. | Eliminates all 6 silent-drop paths and `snake_case` key mangling before RF or Investigation configs depend on composer lowering. |

---

## 9. Revised Milestone Plan and Acceptance Criteria

### Milestone 1 — Minimal Pack Registration and Routed Native-Service Lowering

- **Prerequisites:**
  - Define `PackDescriptor` and `BlueprintTemplate` in `valle-core` (`crates/core/src/packs.rs`) and `valle/packs/`.
  - Register `NativeServiceDescriptor` releases through `VGate` (or shared signed descriptor store) and project them in `ComposerApi::get_catalog` alongside `ComponentRelease`.
  - Fix `lower_with_components` (`crates/vapi/src/services/compose/lower.rs`) to emit real port `ContractId`s, `world.scope`, and explicit `world.routes` (`direct` / `dedupe`).
- **Later additions explicitly deferred:** High-level Mode forms, RF coordination, cross-pack citations.
- **Observable acceptance criteria:**
  1. Loading `investigation` pack registers existing `vextract` and `vprose` capabilities into `ComposerService.GetCatalog` without duplicating `ComponentCatalog`.
  2. A saved `Composition` connecting `vextract → vprose` lowers to Valang with real contracts (`document-pdf-v1`, `document-text-v1`, `prose-observations-v1`), `scope: public`, and `world.routes`, passing `ComponentBinding::authorize_native_service_descriptor` and `valled::deploy::planner` unit and integration tests.

### Milestone 2 — Configuration Correctness, Schema Validation, and Mode-to-Blueprint Compilation

- **Prerequisites (blocks Milestones 3 & 4):**
  - Implement `FiniteF64` in `valang` (`valang.pest`, `value.rs`, `manifest.rs`, `compiler.rs`), recursive value rendering + verbatim keys + explicit unsupported-value errors in `vapi/src/services/compose/aux.rs`, `Object` default preservation in `catalog.rs`, and `JsonValue` round-trip preservation in `vux/src/lib/builder/model.ts`.
  - Add `jsonschema` (`default-features = false`) to `Cargo.toml`/`Cargo.lock` via `cargo fetch --locked` and enforce Draft 2020-12 `configuration_schema` validation in both `VAPI` and `Valled`.
  - Propagate symbol/service timeout and byte limits into `valled::deploy::planner` instead of hardcoded `30s` / `16 MiB` ceilings.
- **Milestone deliverables:**
  - High-level Mode compilation (`Mission Mode` RF template or `Intelligence Mode` intake template) producing a saved `Composition` revision inspectable in `Engineering Mode` (`BuilderWorkspace`).
- **Observable acceptance criteria:**
  1. Automated round-trip tests prove nested objects (`RfSettings.bindings`), numeric arrays (`sample_rates_hz: [2048000]`), empty arrays (`[]`), fractional numbers (`minimum_snr_db: 12.5`), `snake_case` keys (`fft_size`), and object defaults survive `Vux → VAPI → Valang → Valled` byte-accurately, while `NullValue` / `NaN` / invalid keys fail with field-anchored diagnostics.
  2. Existing `.val` fixtures (`ch-robinson.val`, `sact-services.val`, `newageb.val`, `client-valang.val`) compile with unchanged digests.
  3. Mutating a `vextract`, `vprose`, or `vrf` setting to violate its Draft 2020-12 JSON Schema is rejected prior to deployment by both `VAPI` (`ValidateComposition`) and `Valled` (`Deployer::deploy`).
  4. Compiling a high-level Mode form creates a saved `Composition` revision that opens in Engineering Mode, displays its topology and settings without loss, and saves/plans cleanly.

### Milestone 3 — Bounded RF Sensing Mission with Reliable Termination and Provenance

- **Prerequisites:**
  - Author `sact/schemas/vrf-0.1.0.config.schema.json` and `vrf` `NativeServiceDescriptor` (`NativeServicePlacement::ExternalHost`).
  - Add PostgreSQL `missions` state machine + coordinator loop in `valled` (correlating `(rf.capture.v1, rf.iq.v1)` into 2-input `rf-analyze` and optional `rf-compare` jobs) and end-to-end job cancellation (`VAPI → Valled → Vworker → vrf`).
  - Build `sensing-array` Mission Mode launcher + spectrum/hit/provenance inspector in Vux (`XYPaneView` + capture manifest viewer).
- **Observable acceptance criteria — Simulation (`backend: fixture` via `ProcessReceiver` + `Vworker` + `MinIO` + `Vroster`):**
  1. **End-to-end capture & analysis:** Fixed and multi-center scan missions execute `vrf → rf-analyze` (and `rf-compare` against a pinned baseline), producing digest-verified `rf.iq.v1`, `rf.capture.v1`, `rf.analysis.v1`, and `rf.comparison.v1` viewable in Vux with full `job_id`/`execution_id`/`trace_id` lineage.
  2. **Cancellation:** Cancelling an active capture aborts `/v1/invoke`, kills and reaps `vrf capture-worker`, unlocks `DeviceLock`, commits zero partial IQ/manifests, marks the mission `Cancelled`, and allows an immediate subsequent capture to succeed.
  3. **Timeout & budget expiry:** A capture exceeding `maximum_duration_ms` or mission deadline terminates with `operation_timeout` / `Expired`, reaps the worker, unlocks `DeviceLock`, and suppresses downstream `rf-analyze` scheduling.
  4. **Contention & device release:** A second capture targeting a locked `<driver>:<serial>` fails cleanly with `409 device_busy` without disturbing the active capture, and succeeds after the first capture finishes or cancels.
  5. **Process crash & restart recovery:** Restarting `VAPI` mid-capture does not interrupt completion (`valled` finishes `rf-analyze`); killing `Vworker` mid-capture kills/reaps `capture-worker`, releases `DeviceLock`, and surfaces `409 capture_uncertain` (`retryable: false`) rather than silently repeating a physical capture.
- **Observable acceptance criteria — Physical Hardware (`backend: hackrf` on HackRF Pro or `backend: rtlsdr` on RTL-SDR Blog V4):**
  - **Hard gate:** *Milestone 3 physical verification MUST NOT be reported complete until an actual HackRF Pro or RTL-SDR Blog V4 receiver is attached and tested.*
  1. Non-root `udev` permissions (`60-valle-sdr.rules`, DVB blacklist for RTL-SDR V4, no `privileged` container) verified via `vrf discover`.
  2. Live bounded capture + `rf-analyze` succeeds through the deployed stack; Vux displays actual hardware readback (tuned Hz, sample rate, bandwidth, pinned gain stages, host timestamps) and spectrum.
  3. Live cancellation and timeout during physical RF streaming cleanly close the USB handle and allow back-to-back live captures without bus reset.
  4. **Connectivity loss:** Disconnecting the physical USB receiver mid-capture fails the mission cleanly (`acquisition_failed`, zero partial IQ committed), transitions `vrf` `/health/ready` to `503`, and recovers readiness + subsequent capture capability once re-attached.

### Milestone 4 — Document Investigation Workflow with Source-Linked Findings

- **Prerequisites:**
  - Generalize VAPI evidence upload/scheduling beyond the loopback 16 MiB PDF stub; add PostgreSQL persistence + VAPI query/mutation RPCs for observations, attributed source claims, and analyst hypotheses/assessments (replacing demo-only `localStorage` state in Vux).
  - Wire optional bounded `valagent-core::review` execution preserving `ExtractionOrigin` and quote-checked `Citation`s.
- **Observable acceptance criteria:**
  1. Uploading a PDF (and/or web capture via `vfetch`) through the Investigation Pack blueprint runs `vextract → vprose` via `Vroster` and surfaces `prose-observations-v1` in Vux with one-click navigation to exact PDF page and Unicode code-point highlights.
  2. **Source claim vs. established truth:** Schema, API, and Vux UI enforce a strict distinction between: (a) unreviewed machine **Observations** (text appears at span), (b) **Attributed Source Claims** (*"Document D asserts X"*, preserving speaker/source attribution without asserting `X` is true), and (c) analyst-reviewed **Findings / Hypotheses** (`Supported`, `Contradicted`, `Unresolved`) with reviewer identity and rationale.
  3. **AI attribution & uncertainty:** Every model-assisted review (`valagent-core::review`) records `ExtractionOrigin` (`RolePin`, `ModelInfo`, `TokenUsage`), requires exact verified `Citation` substrings for `Supported`/`Contradicted` verdicts, preserves `Unresolved` uncertainty and `human_review_required: true`, rejects fabricated quotes, and never auto-promotes model output to an established fact.

### Milestone 5 — Coexisting Packs and Cross-Domain Provenance

- **Additions needed at Milestone 5 (not earlier):**
  - Unified `EvidenceAnchor` (`DocumentSpanAnchor` | `RfObservationAnchor`) in `valle-core` and Vux citation resolver.
- **Observable acceptance criteria:**
  1. Both `investigation` and `sensing-array` packs load simultaneously in a single Valle deployment and Vux workspace; switching across `Intelligence`, `Mission`, and `Engineering` modes operates on the same underlying blueprints and evidence catalog.
  2. An investigation hypothesis/finding cites both an attributed PDF filing claim (`DocumentSpanAnchor`) and a bounded RF analysis observation (`RfObservationAnchor` referencing `rf.analysis.v1` + `rf.capture.v1`), and clicking each citation in Vux opens the exact PDF page highlight and the exact RF spectrum/manifest view with verified digests.

### Milestone 6 — Mission Mapping, Nils Extraction, Eli Stream Unification, and Sensing Expansion

- **Later additions (explicitly out of critical path for Milestones 1–5):**
  1. **Mission mapping:** Geospatial receiver placement and observation overlay in Vux Mission Mode.
  2. **Nils extraction:** Promote `valled`'s Milestone 3 `missions` coordinator and receiver lease protocol into standalone **Nils Platform** (multi-node assignment, fusion, history) and **Nils Edge** (offline local spool, deterministic reactions, single-arbiter scheduling).
  3. **Eli unification:** Evolve **Eli** (`eli-device` + `vrf` backends) under **Nils Edge** so continuous sweep/dwell monitoring and bounded `ObjectRef` captures share one receiver arbiter cleanly.
  4. **Multi-modal sensing:** Add camera, LiDAR, and cooperative multi-receiver array capabilities to `sensing-array` using the same pack, blueprint, and provenance contracts.

---

## 10. Material Decisions Requiring Review Before Implementation

Routine engineering choices (`jsonschema` with `default-features = false`, `FiniteF64` representation, verbatim setting keys, preserving `Composition` wire names with glossary mapping, and `EvidenceAnchor` union shape) are settled in the recommendations above. Only **three material decisions** affect cross-repository scope, security boundaries, or service responsibilities and warrant explicit sign-off before implementation starts:

1. **RF Sequencing — Path 1 (Recommended) vs. Path 2:** Confirm whether Milestone 3 should ship on existing `Sact vrf + Vact rf-analyze/rf-compare` with a Nils-shaped PostgreSQL mission coordinator in `valled` (**Path 1**), deferring standalone `nils` daemon extraction and `eli` stream unification to Milestone 6, rather than building standalone `nils`/`eli` services before Milestone 3 (**Path 2**).
2. **Hardware Deployment Boundary — Option D4-A (Recommended) vs. Option D4-B:** Confirm whether adding `NativeServicePlacement::ExternalHost` so in-cluster `Vworker` can invoke a host-resident `vrf serve` systemd service over an authenticated pinned endpoint (**Option D4-A**, avoiding privileged containers and k3s containerd device-cgroup changes) is approved over keeping `vrf` strictly as a pod loopback sidecar with host containerd USB cgroup customization (**Option D4-B**).
3. **`VGate` Scope for Native Services in Milestone 1:** Confirm whether `VGate` (`crates/vgate`) should be extended in Milestone 1 to store and serve signed `NativeServiceDescriptor` releases alongside `ComponentRelease` (aligning with `docs/vapi-todo.md`'s single-registry rule), or whether `VAPI` should temporarily load `VALLED_NATIVE_SERVICE_DESCRIPTORS_JSON` in Milestone 1 and move native descriptors into `VGate` before Milestone 3.
