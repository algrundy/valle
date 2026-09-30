# Remaining Services and Security TODO

For the seed-data investigation and proposed Vux workflow, see
[YZY investigation TODO](YZY-INVESTIGATION-TODO.md).

## Acquisition follow-up: pages, downloads, and uploads

The existing page-capture path is the first working slice of external acquisition.
Keep HTTP fetching as one source path for HTML, API responses, and downloadable
files; add uploads as another source path. Both should produce durable evidence
references that downstream extraction and Vux can consume.

- [ ] Run `crates/vproxy/scripts/e2e.sh` and retain a known-good receipt. Verify
  that two submissions for one observation cause one origin fetch and one WARC
  receipt, while a later observation produces another capture. Use this as the
  regression checkpoint before broadening the contracts.
- [ ] Generalize `PageFetchJob` / `PageWork` into an HTTP fetch contract without
  breaking the existing page producer. Let the configured capture policy accept
  HTML and permitted downloadable media types; preserve the URL, response
  headers, content type, byte count, digest, and redirect chain. Do not route a
  response into a separate pipeline solely because its path ends in `.pdf` or
  `.csv`.
- [ ] Make large downloads bounded end to end. Vproxy already streams into
  staging, but Vnet currently loads the staged body and assembles the WARC
  record in memory. Stream verification and evidence writing, set explicit size
  and time limits, and keep large payloads out of in-memory Parquet batches.
- [ ] Add an authenticated upload admission path. Stage uploaded bytes with a
  size and SHA-256 digest, record submitter, investigation/namespace, filename
  and declared media type, and verify the committed object before issuing a
  receipt. Do not invent an HTTP response for a user-uploaded file.
- [ ] Define one versioned evidence/artifact receipt for HTTP captures and
  uploads, with a source-specific reference alongside shared object location,
  digest, media type, size, provenance, and commit time. Keep extraction and
  Vux consumers dependent on that receipt rather than on a page-only payload.
- [ ] Keep deduplication tied to source semantics: HTTP work is unique within
  an observation window, while identical upload bytes may share storage without
  erasing distinct submissions or their provenance. Test retries, conflicting
  bytes, interrupted transfers, and repeat observations.
- [ ] Prove one HTML page, one downloadable file, and one upload through receipt
  lookup and downstream extraction. Show each source and its evidence state in
  Vux before adding more acquisition types.

**Done when:** all three inputs yield inspectable, durable evidence receipts;
large downloads stay within configured memory bounds; retries neither duplicate
logical work nor hide a later observation or distinct upload.

## K3s actuator follow-up

- [ ] Encode world and runner identifiers into Kubernetes-safe label values.

  Valle identifiers are not constrained to Kubernetes' 63-character label-value
  format. Preserve the full identifiers in annotations, use deterministic
  collision-resistant values in labels/selectors, and add tests for long IDs and
  every punctuation character accepted by Core.

- [ ] Put a process-level deadline around every `kubectl` operation.

  Apply, get, patch, delete, version, and rollout commands must all be bounded.
  On timeout, terminate and reap the child process and return clipped, redacted
  diagnostics so a stuck Kubernetes connection cannot stall Valled's controller.

- [ ] Replace the deleted Docker runtime documentation with the k3s workflow.

  Update `crates/valled/examples/README.md`, `docs/deployment-runbook.md`,
  `docs/deployment-lifecycle.md`, `docs/vux-deployment.md`, and the
  `docs/valled-round-trip/` sequence. Remove obsolete `VALLE_RUNTIME=docker` and
  `VALLE_DOCKER_*` instructions, while retaining clearly marked historical notes
  only where they are useful.

## Current Foundation

The current implementation already provides:

- Valled-owned sealed-resource envelope types.
- Real age/X25519 encryption.
- Asynchronous encryption and provider interfaces.
- Plaintext zeroization after encryption.
- Deployment, world, runner, service, resource, key-version, and expiration binding.
- Ciphertext digest and size validation.
- Static public recipient-key support.
- Service-specific deployment configuration.
- Docker identity-file mounting.
- Kubernetes identity mounting.
- Encrypted service resource JSON passed into Vworker containers.
- Separation between descriptor signing keys and resource encryption keys.
- Plaintext PostgreSQL and ClickHouse URLs withheld from service-lane environments.

The remaining work is to connect this foundation end to end.

## Runtime Elasticity Follow-up

- [ ] Distinguish unsupported graceful-retirement operations from actuator failures.

  `RuntimeActuator::list_replicas` needs a typed unsupported/capability result. Valled may skip graceful retirement only when an actuator explicitly does not implement it. Docker, Kubernetes, transport, authentication, and inventory errors must fail the reconciliation attempt and leave replicas intact; they must never fall through to forced drift pruning.

  Add tests proving that an unsupported actuator takes the documented fallback path while an operational listing failure neither signals nor removes a replica.

- [ ] Drain excess replicas concurrently under a bounded reconciliation deadline.

  Select and signal every excess replica first, then monitor their stopped/failed observations concurrently or as a batch. Do not wait `replica_count × shutdown_grace` serially. The control loop needs a bounded total duration so one large scale-down cannot prevent unrelated deployments from reconciling.

  Preserve highest-numbered-first selection, graceful completion where possible, forced removal only after the deadline, and per-replica error reporting. Add tests for successful parallel drain, mixed success and timeout, and continued reconciliation of another deployment during a large scale-down.

## Priority 0: Complete the End-to-End Security Path

- [ ] Implement a production `ServiceResourceProvider` in Valled.

  It should retrieve resource credentials from VGate, Vault, or the selected secret broker using `ServiceIdentity`. It must use authenticated TLS, request timeouts, bounded responses, explicit resource versions, and redacted errors.

- [ ] Define how services request resource aliases.

  A service should declare logical aliases such as `fact-store`, `evidence-store`, or `approved-http-source`. It must not supply arbitrary database URLs or secret values through Valang.

- [ ] Authorize every resource lookup.

  Validate tenant, world, deployment, service component, release, capability, requested resource kind, and permitted access mode before returning plaintext to Valled.

- [ ] Wire `ServiceSecurity` into Valled’s production startup.

  Construct the resource provider, recipient-key provider, and `AgeX25519Encryptor`, then install them through `Deployer::with_service_security`.

- [ ] Fail closed when security is enabled but incomplete.

  Valled startup or deployment must fail if a required resource provider, recipient public key, key identifier, or encryption implementation is missing.

- [ ] Implement Vworker sealed-resource bootstrap.

  Vworker must parse `VWORKER_SEALED_RESOURCES_JSON`, load its private identity from `VWORKER_SERVICE_IDENTITY_FILE`, decrypt each envelope, and reject any invalid item before reporting ready.

- [ ] Verify the inner encrypted context.

  After decryption, Vworker must compare every inner field to the public envelope context:

  - Envelope ID
  - Deployment ID
  - World ID
  - Runner ID
  - Service ID
  - Resource alias
  - Resource ID
  - Credential version
  - Recipient key ID
  - Creation time
  - Expiration time

- [ ] Zeroize decrypted plaintext.

  Decrypted byte buffers, intermediate JSON, connection strings, token values, and private identities must be dropped and zeroized as soon as their derived clients are constructed.

- [ ] Delay readiness until bootstrap succeeds.

  A service must not publish `Ready` or pass its health check until all required resources have been decrypted, validated, and converted into working host resources.

## Typed Resource Handling

- [ ] Keep `EnvelopeAlgorithm` exclusively cryptographic.

  It selects the decryption implementation and must not double as a service-behavior flag.

- [ ] Add a typed `ResourceKind`.

  Suggested initial variants:

  ```rust
  PostgresCredentials
  ClickhouseCredentials
  MinioCredentials
  HttpBearerToken
  TlsIdentity
  SigningKey
  Opaque
  ```

- [ ] Add a typed exposure policy.

  Suggested variants:

  ```rust
  HostClient
  Memory
  ManagedFile
  ```

- [ ] Duplicate resource kind and exposure policy inside the encrypted context.

  Vworker must verify them after decryption to prevent type confusion or replay into another resource slot.

- [ ] Reject arbitrary environment-variable names and filesystem paths.

  Managed files should map to predefined slots. Host clients should map to approved Valle capabilities.

- [ ] Avoid plaintext secret environment variables.

  Prefer in-memory clients. Use read-only `0600` files on tmpfs only when a library requires a file.

- [ ] Connect resource kinds to capability checks.

  A PostgreSQL resource must require an authorized PostgreSQL capability. A service must not convert an opaque resource into a more privileged host client.

## Key System

- [ ] Define recipient-key ownership.

  Prefer per-tenant, per-service class, or per-deployment recipients over one global private identity shared by every service.

- [ ] Build recipient public-key registration.

  Valled needs a provider that can select the correct public key using service and deployment identity.

- [ ] Keep private keys outside Valled.

  Valled encrypts using public keys. Private identities should be provisioned directly into the intended Vworker runtime through Kubernetes Secrets, Docker secret mounts, or a future workload identity system.

- [ ] Add key lifecycle state.

  Track:

  - Key ID
  - Algorithm
  - Owner
  - Created time
  - Activation time
  - Retirement time
  - Revocation state
  - Allowed service scope

- [ ] Implement rotation overlap.

  New deployments should encrypt to the new key while existing workers may continue decrypting with the retiring key during a bounded transition.

- [ ] Implement key revocation.

  Revoked recipient keys must not be selected for new envelopes. Decide whether revocation triggers immediate service replacement.

- [ ] Never reuse descriptor signing keys.

  Ed25519 descriptor verification and X25519 resource encryption must remain separate key families.

- [ ] Add key-selection audit events.

  Record key identifiers and versions, never private keys or plaintext resource values.

## Resource and Credential Rotation

- [ ] Use `credential_version` as an actual concurrency and rotation boundary.

- [ ] Reject older credentials when the resource policy requires a newer version.

- [ ] Define how a credential change reaches an active service.

  The first implementation may safely create a replacement container with a newly sealed bundle, verify it, switch work, and drain the old container.

- [ ] Support rotation without republishing a component release.

  Resource configuration belongs to the deployment/runtime layer and should rotate independently from Wasm and WIT artifacts.

- [ ] Add expiration-aware replacement.

  Valled should replace a service before its credential envelope expires, leaving enough overlap to verify the new instance.

- [ ] Prevent rollback to revoked credentials.

  Deployment rollback must reauthorize resources and reseal them rather than blindly reusing old ciphertext.

## Service Runtime

- [ ] Parse the service-lane environment during Vworker startup.

- [ ] Build a typed resource registry before constructing the service runner.

- [ ] Make host adapters retrieve clients by approved resource alias.

- [ ] Prevent guest components from reading arbitrary credentials.

  The component should call capability-controlled host functions rather than receive database passwords.

- [ ] Complete genuine resident-service behavior.

  The current service runner shares the regular component execution path. Define whether the Wasm service should be instantiated once and handle repeated jobs without reinstantiation.

- [ ] Define a service lifecycle ABI if residency is required.

  Possible lifecycle:

  ```text
  initialize(configuration)
  ready()
  process(work)
  flush()
  shutdown()
  ```

- [ ] Pass ordinary non-secret `with` configuration during initialization or invocation as appropriate.

- [ ] Keep sealed resources out of ordinary component configuration.

- [ ] Define graceful service shutdown.

  Writers may need to flush batches or commit transactions before the container exits.

- [ ] Define service-specific health.

  Container health alone is insufficient if the underlying database client cannot authenticate or reach its target.

## Storage and Transport

- [ ] Decide whether ciphertext remains in environment variables.

  The current bounded implementation is acceptable for small bundles. Larger bundles should be stored immutably in MinIO and passed to Vworker as an authenticated object reference plus digest.

- [ ] Never place plaintext credentials in MinIO deployment plans.

- [ ] Ensure deployment-plan APIs do not unnecessarily expose ciphertext.

  Ciphertext is not plaintext, but catalog and UI callers generally do not need it.

- [ ] Add explicit maximum envelope, bundle, and decrypted-resource sizes.

- [ ] Ensure NATS work envelopes carry resource identifiers only.

  Jobs must not carry credentials, recipient private keys, or configuration overrides.

## Auditing and Redaction

- [ ] Record resource authorization decisions without secret values.

- [ ] Record sealing success or failure using resource alias, resource ID, credential version, and key ID.

- [ ] Record Vworker decryption and initialization outcomes without ciphertext or plaintext.

- [ ] Audit key activation, rotation, retirement, and revocation.

- [ ] Add centralized secret redaction for error chains.

- [ ] Verify debug formatting cannot expose secret-bearing types.

- [ ] Ensure panic reports and tracing spans never contain decrypted configuration.

- [ ] Keep health telemetry operational and content-free.

## Failure Behavior

- [ ] Define retryable versus terminal resource-provider failures.

- [ ] Do not publish or stage a deployment when required sealing fails.

- [ ] Do not report a service healthy when decryption or client initialization fails.

- [ ] Preserve the previously active revision when a candidate service cannot initialize.

- [ ] Make partial resource bundles invalid.

  If a service requires three resources and receives only two, it must fail rather than run partially configured.

- [ ] Define behavior when an external secret broker is unavailable during reconciliation.

- [ ] Ensure existing healthy services are not destroyed merely because new credentials cannot currently be obtained.

## Security Tests

- [ ] Correct-key encryption and decryption.
- [ ] Wrong private key.
- [ ] Unknown recipient key ID.
- [ ] Revoked recipient key.
- [ ] Ciphertext modification.
- [ ] Ciphertext truncation.
- [ ] Public-context modification.
- [ ] Cross-deployment replay.
- [ ] Cross-world replay.
- [ ] Cross-runner replay.
- [ ] Cross-service replay.
- [ ] Cross-resource-alias replay.
- [ ] Expired envelope.
- [ ] Future-dated envelope beyond permitted clock skew.
- [ ] Duplicate resource alias.
- [ ] Oversized secret.
- [ ] Oversized ciphertext bundle.
- [ ] Resource-kind and exposure mismatch.
- [ ] Capability mismatch.
- [ ] Missing identity file.
- [ ] Insecure identity-file permissions.
- [ ] Missing required resource.
- [ ] Resource provider timeout.
- [ ] Resource provider returns stale credential version.
- [ ] Secret absent from logs, environment, errors, and stored plaintext.
- [ ] Docker integration.
- [ ] Kubernetes integration.
- [ ] Credential rotation with parallel old and new instances.
- [ ] Rollback after credential revocation.

## Recommended Delivery Order

1. Define `ResourceKind` and exposure policy.
2. Implement Vworker decryption and context verification.
3. Build the Vworker typed resource registry.
4. Implement one complete resource type, preferably PostgreSQL or ClickHouse.
5. Implement a development Valled resource provider.
6. Wire `ServiceSecurity` into Valled startup.
7. Run an end-to-end Docker service deployment.
8. Replace the development provider with authenticated VGate integration.
9. Add per-service key selection and rotation.
10. Implement resident service initialization and graceful shutdown.
11. Add Kubernetes end-to-end coverage.
12. Harden auditing, revocation, and rollback.

The first meaningful vertical slice is complete when one Valang service can name a logical database resource, Valled can authorize and seal it, Vworker can decrypt it, the service can construct a capability-limited client, and no plaintext credential appears in Valang, NATS, MinIO plans, container environment variables, PostgreSQL, or logs.
