use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde::Serialize;

/// Every failure mode the release-registration handler can hit.
///
/// The `Display` text for each variant is what the *caller* sees. Anything
/// that might leak internal state (file paths, SQL errors, dependency
/// internals) goes through `Internal` instead, which logs the real error
/// server-side and returns a flat, generic message to the client. Never add
/// a variant that forwards a raw `anyhow::Error` string to the response body.
#[derive(Debug)]
pub enum AppError {
    /// Missing or unrecognized bearer token.
    Unauthenticated,
    /// Well-formed signature, but `signing_key_id` isn't in the trusted keyring.
    UntrustedSigner,
    /// Ed25519 verification failed against the recomputed signing payload.
    InvalidSignature,
    /// The release failed `ComponentRelease::validate()` or basic shape checks.
    InvalidRelease(String),
    /// Malformed request independent of the release payload itself
    /// (missing/mismatched `Idempotency-Key`, bad JSON, etc).
    BadRequest(String),
    /// Same digest already registered with different content.
    Conflict(String),
    /// Body exceeded the configured size cap.
    PayloadTooLarge,
    /// Anything else — storage failures, IO, logic bugs. Logged in full,
    /// never echoed back to the caller.
    Internal(anyhow::Error),
}

impl std::fmt::Display for AppError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AppError::Unauthenticated => write!(f, "unauthenticated"),
            AppError::UntrustedSigner => write!(f, "untrusted signer"),
            AppError::InvalidSignature => write!(f, "invalid signature"),
            AppError::InvalidRelease(msg) => write!(f, "invalid release: {msg}"),
            AppError::BadRequest(msg) => write!(f, "bad request: {msg}"),
            AppError::Conflict(msg) => write!(f, "conflict: {msg}"),
            AppError::PayloadTooLarge => write!(f, "payload too large"),
            AppError::Internal(_) => write!(f, "internal error"),
        }
    }
}

impl std::error::Error for AppError {}

impl From<anyhow::Error> for AppError {
    fn from(value: anyhow::Error) -> Self {
        AppError::Internal(value)
    }
}

#[derive(Serialize)]
struct ErrorBody {
    error: String,
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let status = match &self {
            AppError::Unauthenticated => StatusCode::UNAUTHORIZED,
            AppError::UntrustedSigner => StatusCode::FORBIDDEN,
            AppError::InvalidSignature => StatusCode::UNAUTHORIZED,
            AppError::InvalidRelease(_) => StatusCode::UNPROCESSABLE_ENTITY,
            AppError::BadRequest(_) => StatusCode::BAD_REQUEST,
            AppError::Conflict(_) => StatusCode::CONFLICT,
            AppError::PayloadTooLarge => StatusCode::PAYLOAD_TOO_LARGE,
            AppError::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
        };

        if let AppError::Internal(err) = &self {
            // Full detail stays server-side.
            tracing::error!(error = ?err, "internal error handling component-release request");
        } else {
            tracing::warn!(error = %self, "rejected component-release request");
        }

        let body = Json(ErrorBody {
            error: self.to_string(),
        });
        (status, body).into_response()
    }
}
