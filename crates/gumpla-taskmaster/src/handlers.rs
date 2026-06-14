use crate::protocol::TaskMessage;
use crate::state::TaskmasterState;
use anyhow::Result;
use tracing::{info, warn};
use uuid::Uuid;

pub async fn handle_message(state: &TaskmasterState, msg: TaskMessage) -> Result<()> {
    let task_id = Uuid::new_v4().to_string();
    let kind = message_kind(&msg);

    state.clickhouse.record_task_started(&task_id, kind).await?;

    let result = match msg {
        TaskMessage::ArtifactReady(msg) => handle_artifact_ready(state, msg).await,
        TaskMessage::WarcRolled(msg) => handle_warc_rolled(state, msg).await,
        TaskMessage::NormalizeSource(msg) => handle_normalize_source(state, msg).await,
        TaskMessage::ExtractPdfText(msg) => handle_extract_pdf_text(state, msg).await,
        TaskMessage::IndexDocument(msg) => handle_index_document(state, msg).await,
        TaskMessage::RunAnalysis(msg) => handle_run_analysis(state, msg).await,
    };

    match result {
        Ok(()) => {
            state.clickhouse.record_task_completed(&task_id).await?;
            Ok(())
        }
        Err(err) => {
            state
                .clickhouse
                .record_task_failed(&task_id, &err.to_string())
                .await?;
            Err(err)
        }
    }
}

fn message_kind(msg: &TaskMessage) -> &'static str {
    match msg {
        TaskMessage::ArtifactReady(_) => "artifact_ready",
        TaskMessage::WarcRolled(_) => "warc_rolled",
        TaskMessage::NormalizeSource(_) => "normalize_source",
        TaskMessage::ExtractPdfText(_) => "extract_pdf_text",
        TaskMessage::IndexDocument(_) => "index_document",
        TaskMessage::RunAnalysis(_) => "run_analysis",
    }
}

async fn handle_artifact_ready(
    _state: &TaskmasterState,
    msg: gumpla_core::task::ArtifactReady,
) -> Result<()> {
    info!(
        bucket=%msg.bucket,
        object_key=%msg.object_key,
        source_id=?msg.source_id,
        content_type=?msg.content_type,
        "artifact ready"
    );
    Ok(())
}

async fn handle_warc_rolled(
    _state: &TaskmasterState,
    msg: gumpla_core::task::WarcRolled,
) -> Result<()> {
    info!(
        bucket=%msg.bucket,
        object_key=%msg.object_key,
        bytes=msg.size_bytes,
        flows=msg.flow_count,
        sha256=%msg.sha256,
        "warc rolled; ready for WARC indexing pass"
    );
    Ok(())
}

async fn handle_normalize_source(
    state: &TaskmasterState,
    msg: gumpla_core::task::NormalizeSource,
) -> Result<()> {
    let config_path = state
        .source_config_dir
        .join(format!("{}.yaml", msg.source_id));

    warn!(
        source_id=%msg.source_id,
        config_path=%config_path.display(),
        bucket=%msg.bucket,
        object_key=%msg.object_key,
        "normalize_source handler skeleton; next patch streams source parser into ClickHouse"
    );
    Ok(())
}

async fn handle_extract_pdf_text(
    _state: &TaskmasterState,
    msg: gumpla_core::task::ExtractPdfText,
) -> Result<()> {
    info!(
        bucket=%msg.bucket,
        object_key=%msg.object_key,
        content_type=?msg.content_type,
        "pdf text extraction requested"
    );
    Ok(())
}

async fn handle_index_document(
    _state: &TaskmasterState,
    msg: gumpla_core::task::IndexDocument,
) -> Result<()> {
    info!(document_id=%msg.document_id, index_name=?msg.index_name, "index document requested");
    Ok(())
}

async fn handle_run_analysis(
    _state: &TaskmasterState,
    msg: gumpla_core::task::RunAnalysis,
) -> Result<()> {
    info!(analysis_id=%msg.analysis_id, scope_json=?msg.scope_json, "analysis requested");
    Ok(())
}
