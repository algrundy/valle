use std::{collections::BTreeMap, sync::Arc};

use axum::{
    Json, Router,
    extract::State,
    http::HeaderMap,
    response::IntoResponse,
    routing::{get, post},
};
use serde::Serialize;
use valle_core::{objects::DigestAlgorithm, releases::ComponentRelease};

use crate::{
    auth::PublisherTokens,
    error::AppError,
    signing::{self, TrustedSigningKeys},
    store::{NewRelease, ReleaseStore},
};

pub struct AppState {
    pub store: Arc<dyn ReleaseStore>,
    pub publisher_tokens: PublisherTokens,
    pub trusted_signing_keys: TrustedSigningKeys,
}

pub fn router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .route("/v1/component-releases", post(post_component_release))
        .route("/v1/component-map", get(get_component_map))
        .with_state(state)
}

async fn healthz() -> &'static str {
    "ok"
}

/// Returns the currently selected signed release for every registered
/// component. Older immutable releases stay in SQLite for audit and pinned
/// deployments, but are deliberately omitted from this discovery response.
async fn get_component_map(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<BTreeMap<String, ComponentRelease>>, AppError> {
    let caller_id = authenticate(&state, &headers)?;
    let stored_releases = state.store.get_current_releases().await?;
    let mut components = BTreeMap::new();

    for stored in stored_releases {
        let release: ComponentRelease = serde_json::from_slice(&stored.release_json)
            .map_err(|error| AppError::Internal(anyhow::anyhow!(error)))?;
        release
            .validate()
            .map_err(|error| AppError::Internal(anyhow::anyhow!(error)))?;

        if release.component_id != stored.component_id || release.version != stored.version {
            return Err(AppError::Internal(anyhow::anyhow!(
                "stored release metadata does not match its release document"
            )));
        }
        if release.descriptor.catalog.kind.as_str() != stored.component_kind
            || release.descriptor.catalog.execution_mode.as_str() != stored.execution_mode
            || release.descriptor.catalog.reference != stored.catalog_ref
            || release.descriptor.catalog.display_name != stored.display_name
        {
            return Err(AppError::Internal(anyhow::anyhow!(
                "stored catalog indexes do not match their release document"
            )));
        }

        if components
            .insert(release.component_id.clone(), release)
            .is_some()
        {
            return Err(AppError::Internal(anyhow::anyhow!(
                "multiple current releases exist for one component"
            )));
        }
    }

    tracing::info!(
        caller_id,
        component_count = components.len(),
        "served component map"
    );
    Ok(Json(components))
}

#[derive(Serialize)]
struct AcceptedResponse {
    status: &'static str,
    component_id: String,
    version: String,
    digest: String,
}

/// Mirrors `vactl`'s `handoff_release`: a signed `ComponentRelease` arrives
/// as a JSON body with an `Authorization: Bearer <token>` header and an
/// `Idempotency-Key` header set to the descriptor digest.
///
/// This function is deliberately transport-agnostic in spirit — everything
/// past "we have an authenticated caller and a parsed `ComponentRelease`"
/// doesn't touch axum types, so the same sequence can be lifted into a
/// tonic service method when this moves to gRPC without re-deriving the
/// security checks.
async fn post_component_release(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(release): Json<ComponentRelease>,
) -> Result<impl IntoResponse, AppError> {
    let publisher_id = authenticate(&state, &headers)?;
    let (outcome, digest_hex) = register_release(&state, &release, &headers, publisher_id).await?;

    let status = match outcome {
        RegisterOutcome::Registered => axum::http::StatusCode::CREATED,
        RegisterOutcome::AlreadyRegistered => axum::http::StatusCode::OK,
    };
    let body = AcceptedResponse {
        status: match outcome {
            RegisterOutcome::Registered => "registered",
            RegisterOutcome::AlreadyRegistered => "already_registered",
        },
        component_id: release.component_id,
        version: release.version,
        digest: digest_hex,
    };
    Ok((status, Json(body)))
}

fn authenticate<'a>(state: &'a AppState, headers: &HeaderMap) -> Result<&'a str, AppError> {
    let header_value = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .ok_or(AppError::Unauthenticated)?;
    let token = header_value
        .strip_prefix("Bearer ")
        .ok_or(AppError::Unauthenticated)?;
    state
        .publisher_tokens
        .authenticate(token)
        .ok_or(AppError::Unauthenticated)
}

enum RegisterOutcome {
    Registered,
    AlreadyRegistered,
}

async fn register_release(
    state: &AppState,
    release: &ComponentRelease,
    headers: &HeaderMap,
    publisher_id: &str,
) -> Result<(RegisterOutcome, String), AppError> {
    // Schema/shape validation the same way vact validates client-side —
    // never trust that because a caller is authenticated, the body is sane.
    release
        .validate()
        .map_err(|error| AppError::InvalidRelease(error.to_string()))?;
    verify_descriptor_binding(release)
        .map_err(|error| AppError::InvalidRelease(error.to_string()))?;

    // `.to_string()` rather than `.to_owned()`/`.into()` deliberately: it
    // produces an owned `String` whether `ContentDigest::hex()` returns
    // `&str` or `String` in the real valle-core, so this doesn't need to
    // guess which.
    let digest_hex = release.descriptor_ref.object.digest().hex().to_string();

    // The Idempotency-Key header must actually BE the descriptor digest,
    // not just present. This stops a client from using an unrelated key to
    // smuggle two different releases through as "the same" idempotent call,
    // or vice versa.
    let idempotency_key = headers
        .get("idempotency-key")
        .and_then(|value| value.to_str().ok())
        .ok_or_else(|| AppError::BadRequest("missing Idempotency-Key header".into()))?;
    if idempotency_key != digest_hex {
        return Err(AppError::BadRequest(
            "Idempotency-Key must equal the descriptor digest".into(),
        ));
    }

    // The actual supply-chain gate: reject anything not signed by a key we
    // hold in the trusted keyring, or whose signature doesn't verify.
    signing::verify_release(release, &state.trusted_signing_keys).map_err(|error| match error {
        signing::VerificationError::UntrustedSigner => AppError::UntrustedSigner,
        signing::VerificationError::MalformedSignature
        | signing::VerificationError::SignatureMismatch => AppError::InvalidSignature,
        signing::VerificationError::RecomputePayloadFailed(error) => AppError::Internal(error),
    })?;

    let release_json =
        serde_json::to_vec(release).map_err(|error| AppError::Internal(anyhow::anyhow!(error)))?;

    if let Some(existing) = state.store.get_by_digest(&digest_hex).await? {
        return if existing.release_json == release_json {
            tracing::info!(
                digest = %digest_hex,
                component_id = %release.component_id,
                version = %release.version,
                publisher_id,
                "idempotent replay of an already-registered release"
            );
            Ok((RegisterOutcome::AlreadyRegistered, digest_hex.to_string()))
        } else {
            // Should be cryptographically impossible for two different
            // release bodies to share a blake3 digest; treat it as a hard
            // conflict rather than silently accepting either version.
            Err(AppError::Conflict(
                "a different release already exists under this digest".into(),
            ))
        };
    }

    state
        .store
        .insert(NewRelease {
            digest_hex: &digest_hex,
            component_id: &release.component_id,
            version: &release.version,
            catalog_ref: &release.descriptor.catalog.reference,
            display_name: &release.descriptor.catalog.display_name,
            component_kind: release.descriptor.catalog.kind.as_str(),
            execution_mode: release.descriptor.catalog.execution_mode.as_str(),
            signing_key_id: &release.descriptor_ref.signing_key_id,
            publisher_id,
            release_json: &release_json,
        })
        .await?;

    tracing::info!(
        digest = %digest_hex,
        component_id = %release.component_id,
        version = %release.version,
        signing_key_id = %release.descriptor_ref.signing_key_id,
        publisher_id,
        "registered component release"
    );
    Ok((RegisterOutcome::Registered, digest_hex.to_string()))
}

/// The signature covers the immutable descriptor object reference. Bind the
/// embedded descriptor to that reference before trusting its catalog fields.
fn verify_descriptor_binding(release: &ComponentRelease) -> anyhow::Result<()> {
    let descriptor = serde_json::to_vec(&release.descriptor)?;
    let reference = &release.descriptor_ref.object;
    anyhow::ensure!(
        reference.digest().algorithm() == DigestAlgorithm::Blake3,
        "release descriptor must use a blake3 digest"
    );
    anyhow::ensure!(
        reference.size_bytes() == descriptor.len() as u64,
        "embedded descriptor size does not match its signed object reference"
    );
    anyhow::ensure!(
        reference.digest().hex() == blake3::hash(&descriptor).to_hex().as_str(),
        "embedded descriptor digest does not match its signed object reference"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use async_trait::async_trait;
    use axum::{
        body::{Body, to_bytes},
        http::{Request, StatusCode},
    };
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use tower::ServiceExt;

    use super::*;
    use crate::{
        auth::hash_token_for_config,
        config::{PublisherConfig, TrustedSigningKeyConfig},
        store::StoredRelease,
    };
    use valle_core::{
        components::{
            AbiVersion, ComponentCatalog, ComponentCatalogKind, ComponentDescriptor,
            ComponentExecutionMode, ComponentId, ComponentPort, ComponentVersion, ContractId,
            WIT_CONTRACT_MEDIA_TYPE,
        },
        objects::{ContentDigest, ObjectRef, SignedObjectRef},
        releases::{COMPONENT_DESCRIPTOR_PAYLOAD_KIND, COMPONENT_DESCRIPTOR_SCHEMA_VERSION},
    };

    struct StaticStore {
        current: Vec<StoredRelease>,
    }

    #[async_trait]
    impl ReleaseStore for StaticStore {
        async fn get_by_digest(&self, _digest_hex: &str) -> anyhow::Result<Option<StoredRelease>> {
            Ok(None)
        }

        async fn get_current_releases(&self) -> anyhow::Result<Vec<StoredRelease>> {
            Ok(self.current.clone())
        }

        async fn insert(&self, _record: NewRelease<'_>) -> anyhow::Result<()> {
            unreachable!("the component-map tests do not publish releases")
        }
    }

    fn test_router(current: Vec<StoredRelease>) -> Router {
        let publisher_tokens = PublisherTokens::load(&[PublisherConfig {
            id: "vapi".to_owned(),
            token_blake3: hash_token_for_config("catalog-token"),
        }])
        .unwrap();
        let verifying_key = ed25519_dalek::SigningKey::from_bytes(&[7_u8; 32]).verifying_key();
        let trusted_signing_keys = TrustedSigningKeys::load(&[TrustedSigningKeyConfig {
            key_id: "development".to_owned(),
            public_key_base64: STANDARD.encode(verifying_key.to_bytes()),
        }])
        .unwrap();

        router(Arc::new(AppState {
            store: Arc::new(StaticStore { current }),
            publisher_tokens,
            trusted_signing_keys,
        }))
    }

    fn object(key: &str, digest_byte: char, media_type: &str) -> ObjectRef {
        ObjectRef::immutable(
            "primary",
            "valle-components",
            key,
            ContentDigest::blake3(digest_byte.to_string().repeat(64)).unwrap(),
            1,
            media_type,
        )
        .unwrap()
    }

    fn release(component_id: &str, version: &str) -> ComponentRelease {
        ComponentRelease {
            component_id: component_id.to_owned(),
            version: version.to_owned(),
            descriptor_ref: SignedObjectRef {
                payload_kind: COMPONENT_DESCRIPTOR_PAYLOAD_KIND.to_owned(),
                schema_version: COMPONENT_DESCRIPTOR_SCHEMA_VERSION,
                object: object("descriptors/release.json", 'a', "application/json"),
                signing_key_id: "development".to_owned(),
                signature: vec![1; 64],
            },
            descriptor: ComponentDescriptor {
                component_id: ComponentId::declared(component_id).unwrap(),
                version: ComponentVersion::declared(version).unwrap(),
                abi: AbiVersion::declared("valle:vact@1.0.0").unwrap(),
                wit_contract: object("wit/component.wit", 'b', WIT_CONTRACT_MEDIA_TYPE),
                artifact: object("wasm/component.wasm", 'c', "application/wasm+component"),
                accepts: BTreeSet::from([ContractId::declared("document.csv").unwrap()]),
                emits: BTreeSet::from([ContractId::declared("records.csv.json").unwrap()]),
                required_capabilities: BTreeSet::new(),
                default_limits: None,
                catalog: ComponentCatalog {
                    reference: "catalog/csv-to-json".to_owned(),
                    display_name: "CSV to JSON".to_owned(),
                    description: "Converts CSV documents into JSON records.".to_owned(),
                    kind: ComponentCatalogKind::Extractor,
                    execution_mode: ComponentExecutionMode::Job,
                    role: "extractor".to_owned(),
                    default_pool: "documents".to_owned(),
                    inputs: vec![ComponentPort {
                        name: "document".to_owned(),
                        label: "Document".to_owned(),
                        description: String::new(),
                        contract: ContractId::declared("document.csv").unwrap(),
                        required: true,
                        multiple: false,
                    }],
                    outputs: vec![ComponentPort {
                        name: "records".to_owned(),
                        label: "Records".to_owned(),
                        description: String::new(),
                        contract: ContractId::declared("records.csv.json").unwrap(),
                        required: false,
                        multiple: false,
                    }],
                    configuration: vec![],
                    tags: BTreeSet::new(),
                },
            },
        }
    }

    #[tokio::test]
    async fn component_map_requires_existing_bearer_authentication() {
        let response = test_router(Vec::new())
            .oneshot(
                Request::builder()
                    .uri("/v1/component-map")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn authenticated_component_map_returns_a_json_map() {
        let release = release("valle.csv-to-json", "1.0.0");
        let release_json = serde_json::to_vec(&release).unwrap();
        let response = test_router(vec![StoredRelease {
            digest_hex: release.descriptor_ref.object.digest().hex().to_owned(),
            component_id: release.component_id.clone(),
            version: release.version.clone(),
            catalog_ref: release.descriptor.catalog.reference.clone(),
            display_name: release.descriptor.catalog.display_name.clone(),
            component_kind: "extractor".to_owned(),
            execution_mode: "job".to_owned(),
            signing_key_id: release.descriptor_ref.signing_key_id.clone(),
            publisher_id: "vact".to_owned(),
            status: "active".to_owned(),
            channel: "development".to_owned(),
            visibility: "private".to_owned(),
            release_json,
            received_at_unix: 1,
            activated_at_unix: Some(1),
            deprecated_at_unix: None,
            revoked_at_unix: None,
            updated_at_unix: 1,
            is_current: true,
        }])
        .oneshot(
            Request::builder()
                .uri("/v1/component-map")
                .header("authorization", "Bearer catalog-token")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response
                .headers()
                .get("content-type")
                .unwrap()
                .to_str()
                .unwrap(),
            "application/json"
        );

        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let components: BTreeMap<String, ComponentRelease> = serde_json::from_slice(&body).unwrap();
        assert_eq!(components.len(), 1);
        assert_eq!(components["valle.csv-to-json"], release);
    }

    #[test]
    fn embedded_catalog_metadata_must_match_the_signed_descriptor_digest() {
        let mut release = release("valle.csv-to-json", "1.0.0");
        let descriptor = serde_json::to_vec(&release.descriptor).unwrap();
        release.descriptor_ref.object = ObjectRef::immutable(
            "primary",
            "valle-components",
            "descriptors/release.json",
            ContentDigest::blake3(blake3::hash(&descriptor).to_hex().to_string()).unwrap(),
            descriptor.len() as u64,
            "application/json",
        )
        .unwrap();

        verify_descriptor_binding(&release).unwrap();
        release.descriptor.catalog.display_name = "Tampered name".to_owned();
        let error = verify_descriptor_binding(&release).unwrap_err();
        assert!(
            error.to_string().contains("descriptor")
                && (error.to_string().contains("size") || error.to_string().contains("digest")),
            "{error:#}"
        );
    }
}
