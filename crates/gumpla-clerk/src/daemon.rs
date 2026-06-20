use std::net::SocketAddr;

use anyhow::{anyhow, Result};
use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::IntoResponse,
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use tantivy::doc;
use tower_http::trace::TraceLayer;
use uuid::Uuid;

use crate::{indexes::MultiIndex, search::{self, SearchRequest}};

#[derive(Clone)]
struct AppState {
    indexes: MultiIndex,
}

pub async fn run_daemon(indexes: MultiIndex, bind_addr: SocketAddr) -> Result<()> {
    let app = Router::new()
        .route("/health", get(health))
        .route("/indexes", get(list_indexes))
        .route("/index/:index/doc", post(index_doc))
        .route("/index/:index/commit", post(commit_index))
        .route("/search", post(search_handler))
        .layer(TraceLayer::new_for_http())
        .with_state(AppState { indexes });

    let listener = tokio::net::TcpListener::bind(bind_addr).await?;
    axum::serve(listener, app).await?;
    Ok(())
}

async fn health() -> Json<serde_json::Value> {
    Json(serde_json::json!({ "ok": true, "service": "gumpla-clerk" }))
}

async fn list_indexes() -> Json<serde_json::Value> {
    Json(serde_json::json!({ "indexes": crate::indexes::MultiIndex::names() }))
}

#[derive(Debug, Deserialize)]
pub struct IndexDocRequest {
    pub doc_id: Option<String>,
    pub doc_type: String,
    pub title: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub source_id: String,
    #[serde(default)]
    pub artifact_id: String,
    #[serde(default)]
    pub entity_id: String,
    #[serde(default)]
    pub fact_id: String,
    #[serde(default)]
    pub ch_table: String,
    #[serde(default)]
    pub ch_key: String,
    #[serde(default)]
    pub evidence_ref: String,
}

#[derive(Debug, Serialize)]
struct IndexDocResponse {
    accepted: bool,
    doc_id: String,
}

async fn index_doc(
    State(state): State<AppState>,
    Path(index_name): Path<String>,
    Json(req): Json<IndexDocRequest>,
) -> Result<Json<IndexDocResponse>, ApiError> {
    let managed = state.indexes
        .named(&index_name)
        .ok_or_else(|| ApiError::bad_request(format!("unknown index `{}`", index_name)))?;

    let fields = &state.indexes.schema;
    let doc_id = req.doc_id.unwrap_or_else(|| format!("{}:{}", req.doc_type, Uuid::new_v4()));

    let mut writer = managed.writer.lock().await;
    writer.add_document(doc!(
        fields.doc_id => doc_id.clone(),
        fields.doc_type => req.doc_type,
        fields.title => req.title,
        fields.body => req.body,
        fields.source_id => req.source_id,
        fields.artifact_id => req.artifact_id,
        fields.entity_id => req.entity_id,
        fields.fact_id => req.fact_id,
        fields.ch_table => req.ch_table,
        fields.ch_key => req.ch_key,
        fields.evidence_ref => req.evidence_ref,
    ))?;

    Ok(Json(IndexDocResponse { accepted: true, doc_id }))
}

async fn commit_index(
    State(state): State<AppState>,
    Path(index_name): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let managed = state.indexes
        .named(&index_name)
        .ok_or_else(|| ApiError::bad_request(format!("unknown index `{}`", index_name)))?;

    let mut writer = managed.writer.lock().await;
    writer.commit()?;

    Ok(Json(serde_json::json!({ "committed": true, "index": index_name })))
}

async fn search_handler(
    State(state): State<AppState>,
    Json(req): Json<SearchRequest>,
) -> Result<Json<search::SearchResponse>, ApiError> {
    Ok(Json(search::search(&state.indexes, req).await?))
}

#[derive(Debug)]
struct ApiError(anyhow::Error, StatusCode);

impl ApiError {
    fn bad_request(message: String) -> Self {
        Self(anyhow!(message), StatusCode::BAD_REQUEST)
    }
}

impl<E> From<E> for ApiError
where
    E: Into<anyhow::Error>,
{
    fn from(err: E) -> Self {
        Self(err.into(), StatusCode::INTERNAL_SERVER_ERROR)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> axum::response::Response {
        let body = Json(serde_json::json!({ "error": self.0.to_string() }));
        (self.1, body).into_response()
    }
}
