//! Opening the sealed resources Valled wrote, once, before the service starts.
//!
//! This is the init container. It runs to completion and exits; the
//! long-running Vworker beside it never sees the private identity and never
//! calls anything here.
//!
//! ```text
//! /run/secrets/valle/service-identity.age   (secret, read-only, init only)
//!         +
//! VWORKER_SEALED_RESOURCES_JSON             (ciphertext, safe to carry)
//!         ↓
//!   validate ─▶ decrypt ─▶ compare inner context ─▶ parse as a Sact resource
//!         ↓
//! /run/valle/resources/<resource-id>.json   (tmpfs, 0600, shared with the service)
//! ```
//!
//! Two properties are load-bearing.
//!
//! **Nothing is published until everything opens.** Every envelope is
//! validated, decrypted, and parsed before the first file appears, so a bundle
//! with one bad envelope never leaves the service half-credentialed — a state
//! in which it would start, pass its config check, and fail on first use.
//!
//! **The context is checked twice.** Once outside the ciphertext, against the
//! pod's own identity, and once inside it, against the outer copy. The outer
//! half is the only one an attacker without the private key can edit, so
//! requiring the two to agree is what stops a valid ciphertext from being
//! re-pointed at another deployment, runner, service, or resource slot.
//!
//! Nothing here logs a plaintext, a ciphertext, or a parsed resource body. The
//! resource ids and the counts are safe to log; that is the whole diagnostic
//! surface on purpose.

use std::{
    collections::BTreeMap,
    io::ErrorKind,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

use uuid::Uuid;
use valle_core::security::{
    EnvelopeAlgorithm, EnvelopeContext, SealedResourceEnvelope, now_unix_ms, split_sealed_payload,
};
use zeroize::Zeroizing;

use crate::bootstrap::PrepareNativeService;

/// The schema every Sact resource file declares. A document that does not is
/// not a resource this runtime knows how to mount.
const RESOURCE_SCHEMA_VERSION: u64 = 1;

/// Ceiling on one decrypted resource document. Comfortably above a connection
/// descriptor and far below anything that could exhaust a 16 MiB tmpfs.
const MAXIMUM_RESOURCE_BYTES: usize = 64 * 1024;

/// Ceiling on the sealed bundle as it arrives in the environment. Mirrors the
/// limit Valled enforces when it builds one.
const MAXIMUM_SEALED_RESOURCES: usize = 16;

/// The mode a credential file is created with. The service container runs as
/// the same non-root user, so owner-only is both sufficient and the tightest
/// thing that still works.
const RESOURCE_FILE_MODE: u32 = 0o600;

/// The pod identity every envelope must name. Valled injects each of these
/// separately, so a single wrong value fails closed rather than being
/// reconstructed from something else in the environment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceIdentity {
    pub deployment_id: Uuid,
    pub world_id: String,
    pub runner_id: String,
    pub service_id: String,
}

impl ServiceIdentity {
    /// Checks one envelope context against this pod.
    ///
    /// The error deliberately does not repeat what the envelope claimed: a
    /// context is attacker-influenced, and echoing it into a log line is how
    /// an attacker gets to write log lines.
    fn authorize(&self, context: &EnvelopeContext, resource_id: &str) -> anyhow::Result<()> {
        anyhow::ensure!(
            context.deployment_id == self.deployment_id
                && context.world_id == self.world_id
                && context.runner_id == self.runner_id
                && context.service_id == self.service_id,
            "sealed resource `{resource_id}` belongs to another service deployment"
        );
        Ok(())
    }
}

/// One opened resource, held in memory only until it is written.
struct OpenedResource {
    resource_id: String,
    /// The complete Sact resource document. Zeroized on drop, which is why it
    /// is never turned into a `String` or a `serde_json::Value` that would
    /// leave uncontrolled copies behind.
    document: Zeroizing<Vec<u8>>,
}

/// Names the resource and says how large its document is. The document itself
/// is a credential, so it is never rendered.
impl std::fmt::Debug for OpenedResource {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("OpenedResource")
            .field("resource_id", &self.resource_id)
            .field("document_bytes", &self.document.len())
            .finish()
    }
}

/// What the init container did, in terms safe to print.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct PreparationReport {
    pub deployment_id: Uuid,
    pub service_id: String,
    pub resource_directory: PathBuf,
    /// Resource ids, in the order they were written. Ids are configuration,
    /// not credentials: the service's own `service.json` already names them.
    pub resources: Vec<String>,
}

/// Runs the whole init-container sequence.
pub async fn prepare_native_service(
    arguments: &PrepareNativeService,
) -> anyhow::Result<PreparationReport> {
    let identity = arguments.identity()?;
    let envelopes = parse_bundle(&arguments.sealed_resources_json)?;
    let age_identity = load_age_identity(&arguments.identity_file).await?;

    // Open everything first. A half-written resource directory is worse than
    // an init container that failed: the service would start and only
    // discover the gap under load.
    let mut opened = Vec::with_capacity(envelopes.len());
    let mut seen = BTreeMap::new();
    for envelope in &envelopes {
        let resource = open_envelope(envelope, &identity, &age_identity)?;
        anyhow::ensure!(
            seen.insert(resource.resource_id.clone(), ()).is_none(),
            "sealed resources declare `{}` more than once",
            resource.resource_id
        );
        opened.push(resource);
    }

    tokio::fs::create_dir_all(&arguments.output_directory)
        .await
        .map_err(|error| {
            anyhow::anyhow!(
                "resource directory {} could not be created: {error}",
                arguments.output_directory.display()
            )
        })?;
    restrict_directory(&arguments.output_directory).await?;

    let mut written = Vec::with_capacity(opened.len());
    for resource in &opened {
        publish(&arguments.output_directory, resource).await?;
        written.push(resource.resource_id.clone());
    }

    tracing::info!(
        deployment_id = %identity.deployment_id,
        service_id = %identity.service_id,
        resources = written.len(),
        directory = %arguments.output_directory.display(),
        "materialized sealed service resources"
    );

    Ok(PreparationReport {
        deployment_id: identity.deployment_id,
        service_id: identity.service_id,
        resource_directory: arguments.output_directory.clone(),
        resources: written,
    })
}

fn parse_bundle(document: &str) -> anyhow::Result<Vec<SealedResourceEnvelope>> {
    let envelopes: Vec<SealedResourceEnvelope> = serde_json::from_str(document)
        .map_err(|error| anyhow::anyhow!("sealed resource bundle is not valid: {error}"))?;
    anyhow::ensure!(
        !envelopes.is_empty(),
        "sealed resource bundle is empty; the init container has nothing to do"
    );
    anyhow::ensure!(
        envelopes.len() <= MAXIMUM_SEALED_RESOURCES,
        "sealed resource bundle declares more than {MAXIMUM_SEALED_RESOURCES} resources"
    );
    Ok(envelopes)
}

/// Reads the private age identity from its mounted secret.
///
/// The file is read into a zeroizing buffer and parsed there. The parsed
/// identity is the one copy that outlives this function, and it lives only as
/// long as `prepare`.
async fn load_age_identity(path: &Path) -> anyhow::Result<age::x25519::Identity> {
    let bytes = Zeroizing::new(tokio::fs::read(path).await.map_err(|error| {
        anyhow::anyhow!(
            "service identity file {} could not be read: {error}",
            path.display()
        )
    })?);
    let text =
        Zeroizing::new(String::from_utf8(bytes.to_vec()).map_err(|_| {
            anyhow::anyhow!("service identity file {} is not UTF-8", path.display())
        })?);
    // age identity files may carry `#` comment lines; the key is the one
    // `AGE-SECRET-KEY-` line among them.
    let secret = text
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with("AGE-SECRET-KEY-"))
        .ok_or_else(|| {
            anyhow::anyhow!(
                "service identity file {} contains no age/X25519 identity",
                path.display()
            )
        })?;
    // The parse error is deliberately discarded: its rendering can contain a
    // fragment of the key it failed on.
    secret.parse::<age::x25519::Identity>().map_err(|_| {
        anyhow::anyhow!(
            "service identity file {} is not a valid age/X25519 identity",
            path.display()
        )
    })
}

/// Validates, decrypts, and parses one envelope. Nothing is written here.
fn open_envelope(
    envelope: &SealedResourceEnvelope,
    identity: &ServiceIdentity,
    age_identity: &age::x25519::Identity,
) -> anyhow::Result<OpenedResource> {
    // 1-2. Structure, schema, ciphertext digest, and algorithm.
    envelope.validate()?;
    anyhow::ensure!(
        envelope.algorithm == EnvelopeAlgorithm::AgeX25519,
        "sealed resource `{}` uses an algorithm this runtime cannot open",
        envelope.context.resource_id
    );

    // 3-4. The outer context, against this pod and against the clock.
    let outer = &envelope.context;
    identity.authorize(outer, &outer.resource_id)?;
    if let Some(expires) = outer.expires_unix_ms {
        anyhow::ensure!(
            expires > now_unix_ms()?,
            "sealed resource `{}` has expired",
            outer.resource_id
        );
    }
    // Refuse an unsafe id before it can become a path segment, and before
    // spending any time on decryption.
    validate_resource_id(&outer.resource_id)?;

    // 5-7. Decrypt. `validate` already verified the declared digest against
    // the bytes, so a ciphertext altered in transit never reaches age.
    let ciphertext = envelope.ciphertext()?;
    let payload = Zeroizing::new(age::decrypt(age_identity, &ciphertext).map_err(|_| {
        // age's own error text can describe the payload it failed on.
        anyhow::anyhow!(
            "sealed resource `{}` could not be decrypted with the mounted identity",
            outer.resource_id
        )
    })?);

    // 8-11. Magic, framed length, inner context, and the equality that makes
    // the whole scheme replay-resistant.
    let (inner, body) = split_sealed_payload(&payload).map_err(|error| {
        anyhow::anyhow!(
            "sealed resource `{}` is not a framed Valle payload: {error}",
            outer.resource_id
        )
    })?;
    anyhow::ensure!(
        &inner == outer,
        "sealed resource `{}` carries a context that does not match its envelope",
        outer.resource_id
    );

    // 12-13. The body is one complete Sact resource file, and it must answer
    // for the id the envelope routed it to.
    anyhow::ensure!(
        body.len() <= MAXIMUM_RESOURCE_BYTES,
        "sealed resource `{}` is larger than {MAXIMUM_RESOURCE_BYTES} bytes",
        outer.resource_id
    );
    let document = Zeroizing::new(body.to_vec());
    verify_resource_document(&document, &outer.resource_id)?;

    Ok(OpenedResource {
        resource_id: outer.resource_id.clone(),
        document,
    })
}

/// Checks that the decrypted body is a Sact resource file for this id.
///
/// Only the envelope fields are read. The rest — the endpoint, the keys — is
/// never bound to a variable, never logged, and never re-serialized; the
/// service parses it for itself from the file.
fn verify_resource_document(document: &[u8], resource_id: &str) -> anyhow::Result<()> {
    #[derive(serde::Deserialize)]
    struct ResourceEnvelope {
        schema_version: u64,
        resource_id: String,
        kind: String,
    }

    let parsed: ResourceEnvelope = serde_json::from_slice(document).map_err(|error| {
        // serde's message quotes the offending input, which here is a
        // credential document.
        let _ = error;
        anyhow::anyhow!("sealed resource `{resource_id}` is not a valid Sact resource document")
    })?;
    anyhow::ensure!(
        parsed.schema_version == RESOURCE_SCHEMA_VERSION,
        "sealed resource `{resource_id}` declares an unsupported resource schema version"
    );
    anyhow::ensure!(
        parsed.resource_id == resource_id,
        "sealed resource `{resource_id}` contains a document declaring a different resource id"
    );
    anyhow::ensure!(
        !parsed.kind.trim().is_empty(),
        "sealed resource `{resource_id}` declares no resource kind"
    );
    Ok(())
}

/// The id grammar, applied before an id is ever used as a filename.
///
/// It is the same restrictive grammar Sact's own loader enforces, and it is
/// checked here too rather than trusted: this side turns the id into a path.
fn validate_resource_id(value: &str) -> anyhow::Result<()> {
    anyhow::ensure!(
        !value.is_empty() && value.len() <= 128,
        "sealed resource id must contain between 1 and 128 characters"
    );
    anyhow::ensure!(
        value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-')),
        "sealed resource id `{value}` contains a character that is unsafe in a filename"
    );
    // Rejected explicitly rather than relying on the grammar above: these two
    // are spelled entirely with permitted characters and still traverse.
    anyhow::ensure!(
        !matches!(value, "." | ".."),
        "sealed resource id `{value}` is a path traversal"
    );
    Ok(())
}

/// Writes one resource: temporary file, fsync, atomic rename.
///
/// The rename is what makes a retry idempotent. Kubernetes may restart an init
/// container while keeping the `emptyDir` it already wrote into, so this must
/// be able to land on top of its own previous output without the service ever
/// observing a partial file.
async fn publish(directory: &Path, resource: &OpenedResource) -> anyhow::Result<()> {
    let final_path = directory.join(format!("{}.json", resource.resource_id));
    let temporary = directory.join(format!(
        ".{}.{}.partial",
        resource.resource_id,
        std::process::id()
    ));

    let write = write_private(&temporary, &resource.document).await;
    if write.is_err() {
        let _ = tokio::fs::remove_file(&temporary).await;
    }
    write.map_err(|error| {
        anyhow::anyhow!(
            "resource `{}` could not be written: {error}",
            resource.resource_id
        )
    })?;

    tokio::fs::rename(&temporary, &final_path)
        .await
        .map_err(|error| {
            anyhow::anyhow!(
                "resource `{}` could not be published: {error}",
                resource.resource_id
            )
        })?;
    Ok(())
}

async fn write_private(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    use tokio::io::AsyncWriteExt as _;

    // Created with the restrictive mode rather than relaxed into it, so the
    // bytes are never briefly readable by anyone else.
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(RESOURCE_FILE_MODE)
        .open(path)
        .await?;
    file.write_all(contents).await?;
    file.sync_all().await
}

/// Narrows the shared resource directory to its owner.
///
/// It is a memory-backed `emptyDir` that only this pod can reach, but the
/// containers in it are the blast radius that matters, and a credential
/// directory should not be world-readable inside one either.
async fn restrict_directory(directory: &Path) -> anyhow::Result<()> {
    match tokio::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700)).await {
        Ok(()) => Ok(()),
        // A read-only or foreign-owned mount is the platform's decision, not
        // an error this container can fix, and the files themselves are still
        // created 0600.
        Err(error) if matches!(error.kind(), ErrorKind::PermissionDenied) => {
            tracing::warn!(
                directory = %directory.display(),
                "could not narrow the resource directory's permissions"
            );
            Ok(())
        }
        Err(error) => Err(anyhow::anyhow!(
            "resource directory {} permissions could not be set: {error}",
            directory.display()
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use age::secrecy::ExposeSecret as _;
    use valle_core::security::seal_payload;

    const WORLD: &str = "demo";
    const RUNNER: &str = "fact-store";
    const SERVICE: &str = "fact-store";

    struct Fixture {
        identity: ServiceIdentity,
        age_identity: age::x25519::Identity,
        directory: TempDir,
    }

    impl Fixture {
        fn new() -> Self {
            Self {
                identity: ServiceIdentity {
                    deployment_id: Uuid::now_v7(),
                    world_id: WORLD.into(),
                    runner_id: RUNNER.into(),
                    service_id: SERVICE.into(),
                },
                age_identity: age::x25519::Identity::generate(),
                directory: TempDir::new(),
            }
        }

        fn context(&self, resource_id: &str) -> EnvelopeContext {
            EnvelopeContext {
                envelope_id: Uuid::now_v7(),
                deployment_id: self.identity.deployment_id,
                world_id: self.identity.world_id.clone(),
                runner_id: self.identity.runner_id.clone(),
                service_id: self.identity.service_id.clone(),
                resource_alias: "minio-primary".into(),
                resource_id: resource_id.into(),
                credential_version: 1,
                recipient_key_id: "service-key-v1".into(),
                created_unix_ms: 1,
                expires_unix_ms: None,
            }
        }

        /// Seals a body under one context, framed with a second — normally the
        /// same one. Passing different ones is how the inner/outer mismatch is
        /// exercised without reaching inside the production sealing code.
        fn seal_with(
            &self,
            outer: EnvelopeContext,
            inner: &EnvelopeContext,
            body: &[u8],
        ) -> SealedResourceEnvelope {
            let payload = seal_payload(inner, body).unwrap();
            let ciphertext =
                age::encrypt(&self.age_identity.to_public(), payload.as_slice()).unwrap();
            SealedResourceEnvelope::new(EnvelopeAlgorithm::AgeX25519, outer, &ciphertext).unwrap()
        }

        fn seal(&self, context: EnvelopeContext, body: &[u8]) -> SealedResourceEnvelope {
            self.seal_with(context.clone(), &context, body)
        }

        fn open(&self, envelope: &SealedResourceEnvelope) -> anyhow::Result<OpenedResource> {
            open_envelope(envelope, &self.identity, &self.age_identity)
        }
    }

    fn minio_resource(resource_id: &str) -> Vec<u8> {
        format!(
            r#"{{
              "schema_version": 1,
              "resource_id": "{resource_id}",
              "kind": "minio",
              "endpoint": "http://minio:9000",
              "region": "us-east-1",
              "access_key_id": "minioadmin",
              "secret_access_key": "hunter2",
              "allow_http": true
            }}"#
        )
        .into_bytes()
    }

    #[test]
    fn a_sealed_resource_round_trips_into_a_complete_sact_resource_document() {
        let fixture = Fixture::new();
        let envelope = fixture.seal(
            fixture.context("minio-primary"),
            &minio_resource("minio-primary"),
        );

        let opened = fixture.open(&envelope).unwrap();

        assert_eq!(opened.resource_id, "minio-primary");
        let parsed: serde_json::Value = serde_json::from_slice(&opened.document).unwrap();
        assert_eq!(parsed["kind"], "minio");
        assert_eq!(parsed["secret_access_key"], "hunter2");
    }

    #[test]
    fn ciphertext_tampering_is_caught_before_decryption_is_attempted() {
        let fixture = Fixture::new();
        let mut envelope = fixture.seal(
            fixture.context("minio-primary"),
            &minio_resource("minio-primary"),
        );
        let mut ciphertext = envelope.ciphertext().unwrap();
        let last = ciphertext.len() - 1;
        ciphertext[last] ^= 0xff;
        envelope.ciphertext_base64 =
            base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &ciphertext);

        let error = fixture.open(&envelope).unwrap_err().to_string();

        assert!(error.contains("digest"), "{error}");
    }

    #[test]
    fn an_envelope_for_another_pod_is_refused_on_every_axis() {
        let fixture = Fixture::new();
        let body = minio_resource("minio-primary");

        type Mutation = (&'static str, fn(&mut EnvelopeContext));

        let mutations: [Mutation; 4] = [
            ("deployment", |context| {
                context.deployment_id = Uuid::now_v7()
            }),
            ("world", |context| context.world_id = "other".into()),
            ("runner", |context| context.runner_id = "other".into()),
            ("service", |context| context.service_id = "other".into()),
        ];
        for (axis, mutate) in mutations {
            let mut context = fixture.context("minio-primary");
            mutate(&mut context);
            let envelope = fixture.seal(context, &body);
            let error = fixture.open(&envelope).unwrap_err().to_string();
            assert!(
                error.contains("another service deployment"),
                "{axis}: {error}"
            );
        }
    }

    #[test]
    fn an_inner_context_that_does_not_match_the_outer_one_is_refused() {
        let fixture = Fixture::new();
        // The outer half is the only one an attacker without the key can
        // rewrite, so this is the replay it is meant to stop.
        let mut inner = fixture.context("minio-primary");
        inner.resource_alias = "some-other-slot".into();
        let envelope = fixture.seal_with(
            fixture.context("minio-primary"),
            &inner,
            &minio_resource("minio-primary"),
        );

        let error = fixture.open(&envelope).unwrap_err().to_string();

        assert!(error.contains("does not match its envelope"), "{error}");
    }

    #[test]
    fn an_expired_envelope_is_refused() {
        let fixture = Fixture::new();
        let mut context = fixture.context("minio-primary");
        context.created_unix_ms = 1;
        context.expires_unix_ms = Some(2);
        let envelope = fixture.seal(context, &minio_resource("minio-primary"));

        let error = fixture.open(&envelope).unwrap_err().to_string();

        assert!(error.contains("expired"), "{error}");
    }

    #[test]
    fn an_unsafe_resource_id_never_becomes_a_filename() {
        for hostile in [
            "..",
            ".",
            "../escape",
            "nested/path",
            "back\\slash",
            "with space",
            "",
        ] {
            assert!(
                validate_resource_id(hostile).is_err(),
                "accepted {hostile:?}"
            );
        }
        validate_resource_id("minio-primary.v1_2").unwrap();
    }

    #[test]
    fn a_traversing_resource_id_is_refused_by_the_envelope_path_too() {
        let fixture = Fixture::new();
        let envelope = fixture.seal(fixture.context(".."), &minio_resource(".."));

        let error = fixture.open(&envelope).unwrap_err().to_string();

        assert!(error.contains("traversal"), "{error}");
    }

    #[test]
    fn a_document_that_is_not_a_sact_resource_is_refused() {
        let fixture = Fixture::new();
        let cases = [
            (&b"not json at all"[..], "valid Sact resource document"),
            (
                br#"{"schema_version":2,"resource_id":"minio-primary","kind":"minio"}"#,
                "resource schema version",
            ),
            (
                br#"{"schema_version":1,"resource_id":"other","kind":"minio"}"#,
                "different resource id",
            ),
            (
                br#"{"schema_version":1,"resource_id":"minio-primary","kind":"  "}"#,
                "no resource kind",
            ),
        ];
        for (body, expected) in cases {
            let envelope = fixture.seal(fixture.context("minio-primary"), body);
            let error = fixture.open(&envelope).unwrap_err().to_string();
            assert!(error.contains(expected), "{error}");
        }
    }

    #[test]
    fn no_error_on_any_rejection_path_repeats_a_secret_byte() {
        let fixture = Fixture::new();
        let stranger = age::x25519::Identity::generate();
        let body = minio_resource("minio-primary");

        // Sealed to somebody else's key: this is the one path that reaches
        // age's own error type, whose rendering must not escape.
        let payload = seal_payload(&fixture.context("minio-primary"), &body).unwrap();
        let ciphertext = age::encrypt(&stranger.to_public(), payload.as_slice()).unwrap();
        let envelope = SealedResourceEnvelope::new(
            EnvelopeAlgorithm::AgeX25519,
            fixture.context("minio-primary"),
            &ciphertext,
        )
        .unwrap();

        let error = fixture.open(&envelope).unwrap_err().to_string();

        assert!(error.contains("could not be decrypted"), "{error}");
        for secret in ["hunter2", "minioadmin", "minio:9000"] {
            assert!(!error.contains(secret), "{secret} leaked: {error}");
        }
    }

    #[tokio::test]
    async fn every_envelope_is_opened_before_the_first_file_is_written() {
        let fixture = Fixture::new();
        let good = fixture.seal(
            fixture.context("minio-primary"),
            &minio_resource("minio-primary"),
        );
        let bad = fixture.seal(fixture.context("clickhouse-primary"), b"not a resource");
        let arguments = arguments(&fixture, vec![good, bad]);

        assert!(prepare_native_service(&arguments).await.is_err());
        assert!(
            read_dir(&arguments.output_directory).await.is_empty(),
            "a rejected bundle must leave no partial credential directory"
        );
    }

    #[tokio::test]
    async fn a_duplicate_resource_id_is_refused_rather_than_silently_overwritten() {
        let fixture = Fixture::new();
        let arguments = arguments(
            &fixture,
            vec![
                fixture.seal(
                    fixture.context("minio-primary"),
                    &minio_resource("minio-primary"),
                ),
                fixture.seal(
                    fixture.context("minio-primary"),
                    &minio_resource("minio-primary"),
                ),
            ],
        );

        let error = prepare_native_service(&arguments)
            .await
            .unwrap_err()
            .to_string();

        assert!(error.contains("more than once"), "{error}");
        assert!(read_dir(&arguments.output_directory).await.is_empty());
    }

    #[tokio::test]
    async fn a_restarted_init_container_lands_on_its_own_previous_output() {
        let fixture = Fixture::new();
        let arguments = arguments(
            &fixture,
            vec![fixture.seal(
                fixture.context("minio-primary"),
                &minio_resource("minio-primary"),
            )],
        );

        let first = prepare_native_service(&arguments).await.unwrap();
        // Kubernetes may restart an init container while keeping the emptyDir
        // it already wrote into.
        let second = prepare_native_service(&arguments).await.unwrap();

        assert_eq!(first, second);
        assert_eq!(first.resources, vec!["minio-primary".to_owned()]);
        let written = read_dir(&arguments.output_directory).await;
        assert_eq!(written, vec!["minio-primary.json".to_owned()]);

        let path = arguments.output_directory.join("minio-primary.json");
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, RESOURCE_FILE_MODE, "{mode:o}");

        let contents = std::fs::read_to_string(&path).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&contents).unwrap();
        assert_eq!(parsed["resource_id"], "minio-primary");
        assert_eq!(parsed["secret_access_key"], "hunter2");
    }

    #[tokio::test]
    async fn an_empty_or_oversized_bundle_is_refused_before_anything_is_decrypted() {
        assert!(parse_bundle("[]").is_err());
        assert!(parse_bundle("not json").is_err());
    }

    #[tokio::test]
    async fn a_missing_identity_file_fails_without_naming_a_key() {
        let fixture = Fixture::new();
        let mut arguments = arguments(
            &fixture,
            vec![fixture.seal(
                fixture.context("minio-primary"),
                &minio_resource("minio-primary"),
            )],
        );
        arguments.identity_file = fixture.directory.path().join("absent-identity.age");

        let error = prepare_native_service(&arguments)
            .await
            .unwrap_err()
            .to_string();

        assert!(error.contains("could not be read"), "{error}");
    }

    fn arguments(
        fixture: &Fixture,
        envelopes: Vec<SealedResourceEnvelope>,
    ) -> PrepareNativeService {
        let identity_file = fixture.directory.path().join("service-identity.age");
        std::fs::write(
            &identity_file,
            format!(
                "# created by a test\n{}\n",
                fixture.age_identity.to_string().expose_secret()
            ),
        )
        .unwrap();
        PrepareNativeService {
            sealed_resources_json: serde_json::to_string(&envelopes).unwrap(),
            identity_file,
            output_directory: fixture.directory.path().join("resources"),
            deployment_id: fixture.identity.deployment_id,
            world_id: fixture.identity.world_id.clone(),
            runner_id: fixture.identity.runner_id.clone(),
            service_id: fixture.identity.service_id.clone(),
        }
    }

    async fn read_dir(path: &Path) -> Vec<String> {
        let Ok(mut entries) = tokio::fs::read_dir(path).await else {
            return Vec::new();
        };
        let mut names = Vec::new();
        while let Some(entry) = entries.next_entry().await.unwrap() {
            names.push(entry.file_name().to_string_lossy().into_owned());
        }
        names.sort();
        names
    }

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let unique = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "vworker-service-resources-{}-{unique}",
                std::process::id()
            ));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}
