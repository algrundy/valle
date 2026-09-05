use std::sync::Arc;

use axum::{
    Json, Router,
    extract::State,
    http::HeaderMap,
    response::IntoResponse,
    routing::{get, post},
};
use serde::Serialize;
use valle_core::releases::ComponentRelease;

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
        .with_state(state)
}

async fn healthz() -> &'static str {
    "ok"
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
