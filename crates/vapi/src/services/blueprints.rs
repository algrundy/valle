//! Fact blueprint dry-run. The preview runs the evaluator the resident fact
//! service runs (`FactBlueprint::evaluate`) over one immutable input artifact
//! whose digest is verified first. It holds no ledger connection: nothing it
//! does can write an assertion.
use std::sync::Arc;

use serde_json::Value;
use tonic::{Request, Response, Status};
use valle_core::{
    objects::{ContentDigest, ObjectRef},
    services::VerifiedTransformDefinition,
};

use crate::proto::{
    FactBlueprintPreview, FactMappingError, PreviewFactBlueprintRequest, ProposedAssertion,
    blueprint_service_server::BlueprintService,
};
use crate::services::missions::{MinioBuckets, typed_reference};

const DEFAULT_MAXIMUM_ROWS: u32 = 10_000;
const MAXIMUM_ROWS: u32 = 100_000;
const MAXIMUM_INPUT_BYTES: u64 = 64 * 1024 * 1024;
const ERROR_LIMIT: usize = 200;

#[derive(Clone, Default)]
pub struct BlueprintApi {
    objects: Option<Arc<MinioBuckets>>,
}

impl BlueprintApi {
    pub fn with_objects(mut self, objects: Arc<MinioBuckets>) -> Self {
        self.objects = Some(objects);
        self
    }
}

#[tonic::async_trait]
impl BlueprintService for BlueprintApi {
    async fn preview_fact_blueprint(
        &self,
        request: Request<PreviewFactBlueprintRequest>,
    ) -> Result<Response<FactBlueprintPreview>, Status> {
        let objects = self
            .objects
            .as_ref()
            .ok_or_else(|| Status::failed_precondition("Object storage is not configured"))?;
        let request = request.into_inner();
        if request.space_id.is_empty() || request.space_id.len() > 120 {
            return Err(Status::invalid_argument("A workspace ID is required"));
        }
        let definition = VerifiedTransformDefinition::parse(&request.definition_json)
            .map_err(|error| Status::invalid_argument(format!("The definition is invalid: {error:#}")))?;
        if definition.definition.fact_blueprint.is_none() && definition.definition.label_mapping.is_none() {
            return Err(Status::invalid_argument(
                "The definition is not a fact blueprint or label mapping (schema 2)",
            ));
        }
        let input = request
            .input
            .ok_or_else(|| Status::invalid_argument("An input artifact is required"))?;
        if input.contract != definition.definition.input_contract.as_str() {
            return Err(Status::invalid_argument(format!(
                "The definition reads {}, but the input is {}",
                definition.definition.input_contract.as_str(),
                input.contract
            )));
        }
        let source = immutable_input(input.object.as_ref())?;
        let bytes = objects.read_verified(&source).await?;
        let document: Value = serde_json::from_slice(&bytes)
            .map_err(|_| Status::invalid_argument("The input artifact is not JSON"))?;
        let maximum_rows = match request.maximum_rows {
            0 => DEFAULT_MAXIMUM_ROWS,
            rows => rows.min(MAXIMUM_ROWS),
        };
        let provenance = match request.provenance {
            Some(record) => {
                let object = immutable_input(record.object.as_ref())?;
                let bytes = objects.read_verified(&object).await?;
                Some(serde_json::from_slice::<Value>(&bytes).map_err(|_| {
                    Status::invalid_argument("The provenance record is not JSON")
                })?)
            }
            None => None,
        };
        let evaluation = match (&definition.definition.fact_blueprint, &definition.definition.label_mapping) {
            (Some(blueprint), _) => blueprint.evaluate(&document, maximum_rows, ERROR_LIMIT),
            (None, Some(mapping)) => mapping.evaluate(&document, provenance.as_ref(), ERROR_LIMIT),
            (None, None) => unreachable!("checked above"),
        };
        Ok(Response::new(FactBlueprintPreview {
            definition_id: definition.definition.id.clone(),
            revision: definition.definition.revision,
            definition_digest: format!("blake3:{}", definition.digest.hex()),
            input_contract: definition.definition.input_contract.as_str().into(),
            output_contract: definition.definition.output_contract.as_str().into(),
            input: Some(typed_reference(&input.contract, &source)),
            rows: evaluation.rows as u64,
            matched: evaluation.matched as u64,
            accepted: evaluation.errors_total == 0,
            errors_total: evaluation.errors_total as u64,
            errors: evaluation
                .errors
                .into_iter()
                .map(|error| FactMappingError {
                    row: error.row.map_or(-1, |row| row as i64),
                    source_record: error.source_record.unwrap_or_default(),
                    field: error.field,
                    pointer: error.pointer,
                    problem: error.problem,
                })
                .collect(),
            assertions: evaluation
                .facts
                .into_iter()
                .map(|fact| {
                    let number = |key: &str| fact.evidence.get(key).and_then(Value::as_u64).unwrap_or(0);
                    let text = |key: &str| {
                        fact.evidence.get(key).and_then(Value::as_str).unwrap_or_default().to_owned()
                    };
                    ProposedAssertion {
                        source_record: fact.source_record,
                        row: fact.row as u64,
                        page: number("page") as u32,
                        start: number("start"),
                        end: number("end"),
                        evidence_ref: text("evidence_ref"),
                        text: text("text"),
                        evidence_json: fact.evidence.to_string(),
                        subject: fact.subject,
                        predicate: fact.predicate,
                        object: fact.object,
                    }
                })
                .collect(),
        }))
    }
}

/// Only content-addressed evidence objects may be previewed; the digest is
/// verified when the bytes are read.
fn immutable_input(object: Option<&crate::proto::ImmutableObjectReference>) -> Result<ObjectRef, Status> {
    let object = object.ok_or_else(|| Status::invalid_argument("An object reference is required"))?;
    let bucket = std::env::var("VAPI_UPLOAD_BUCKET").unwrap_or_else(|_| "valle-evidence".into());
    if object.bucket != bucket {
        return Err(Status::permission_denied("Only evidence artifacts can be previewed"));
    }
    if object.size_bytes == 0 || object.size_bytes > MAXIMUM_INPUT_BYTES {
        return Err(Status::invalid_argument("The input artifact size is out of bounds"));
    }
    let digest = match object.digest_algorithm.as_str() {
        "blake3" => ContentDigest::blake3(&object.digest_hex),
        "sha256" => ContentDigest::sha256(&object.digest_hex),
        _ => return Err(Status::invalid_argument("Unsupported digest algorithm")),
    }
    .map_err(|_| Status::invalid_argument("Invalid digest"))?;
    ObjectRef::immutable(
        &object.store_id,
        &object.bucket,
        &object.object_key,
        digest,
        object.size_bytes,
        &object.media_type,
    )
    .map_err(|_| Status::invalid_argument("Invalid object reference"))
}
