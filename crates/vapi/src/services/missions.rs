//! `MissionService`: the client-facing adapter for bounded missions.
//!
//! VAPI validates a mission against what is actually deployed, writes its
//! immutable request object, and durably accepts it. From then on Valled's
//! mission coordinator owns it (`valled::missions`); nothing here holds
//! mission state, so a client disconnect or a VAPI restart abandons nothing.

use std::{collections::BTreeMap, sync::Arc};

use object_store::{
    ObjectStore, ObjectStoreExt as _, PutMode, PutOptions, PutPayload, aws::AmazonS3Builder,
    path::Path,
};
use serde_json::Value;
use tokio::sync::Mutex;
use tonic::{Request, Response, Status};
use uuid::Uuid;
use valle_core::{
    config_schema::ConfigurationSchema,
    jobs::TypedObjectRef,
    objects::{ContentDigest, DigestAlgorithm, ObjectRef},
    packs::MissionProfile,
};
use valled::{
    data::pgsql::postgres::PostgresRepository,
    missions::{
        Mission as StoredMission, NewMission,
        store::{AcceptError, Accepted, MissionStore},
    },
};

use crate::{
    catalog,
    proto::{
        CancelMissionRequest, GetMissionRequest, ImmutableObjectReference, ListMissionsRequest,
        ListMissionsResponse, Mission, MissionEvent, ReadMissionEvidenceRequest,
        ReadMissionEvidenceResponse, StartMissionRequest, TypedObjectReference,
        mission_service_server::MissionService,
    },
    services::compose::ComposerApi,
};

const MAXIMUM_REQUEST_BYTES: usize = 64 * 1024;
const MAXIMUM_EVIDENCE_BYTES: u64 = 256 * 1024;

#[derive(Clone)]
pub struct MissionApi {
    composer: ComposerApi,
    database: Option<(MissionStore, Arc<PostgresRepository>)>,
    objects: Option<Arc<MinioBuckets>>,
}

impl MissionApi {
    pub fn new(composer: ComposerApi) -> Self {
        Self {
            composer,
            database: None,
            objects: None,
        }
    }

    pub fn with_pool(mut self, pool: sqlx::PgPool) -> Self {
        self.database = Some((
            MissionStore::new(pool.clone()),
            Arc::new(PostgresRepository::new(pool)),
        ));
        self
    }

    pub fn with_objects(mut self, objects: Arc<MinioBuckets>) -> Self {
        self.objects = Some(objects);
        self
    }

    fn database(&self) -> Result<&(MissionStore, Arc<PostgresRepository>), Status> {
        self.database.as_ref().ok_or_else(|| {
            Status::failed_precondition("Missions need VAPI_DATABASE_URL (Valled's database).")
        })
    }

    fn objects(&self) -> Result<&MinioBuckets, Status> {
        self.objects
            .as_deref()
            .ok_or_else(|| Status::failed_precondition("Missions need MINIO_* object storage."))
    }

    async fn respond(&self, mission: StoredMission) -> Result<Response<Mission>, Status> {
        let (store, _) = self.database()?;
        let events = store.events(mission.mission_id).await.map_err(internal)?;
        Ok(Response::new(mission_proto(&mission, &events)))
    }

    /// Everything a start request must agree with before it is accepted:
    /// the blueprint is deployed, the binding exists in the deployed
    /// configuration, and the request satisfies the pack's request schema.
    async fn prepare(&self, request: &StartMissionRequest) -> Result<NewMission, Status> {
        crate::services::compose::store::validate_ids(&request.space_id, &request.composition_id)?;
        if request.request_key.trim().is_empty() || request.request_key.len() > 200 {
            return Err(Status::invalid_argument("a mission needs a request key of 1–200 bytes"));
        }
        let template = self
            .composer
            .packs()
            .template(&request.pack_id, &request.template_id)
            .ok_or_else(|| Status::not_found("no such pack template"))?;
        let profile: &MissionProfile = template.mission.as_ref().ok_or_else(|| {
            Status::failed_precondition("this blueprint template does not run missions")
        })?;
        if request.deadline_seconds == 0 || request.deadline_seconds > profile.maximum_deadline_seconds
        {
            return Err(Status::invalid_argument(format!(
                "the deadline must be between 1 and {} seconds",
                profile.maximum_deadline_seconds
            )));
        }

        // What is deployed, not what is drafted: the latest submitted
        // revision, and the promoted service configuration Valled mounted.
        let source = self
            .composer
            .inbox()?
            .latest_composition_source(&request.space_id, &request.composition_id)
            .await?
            .ok_or_else(|| Status::failed_precondition("deploy this blueprint before starting a mission"))?;
        let stored = self
            .composer
            .store()
            .load(&request.space_id, &request.composition_id, Some(source.revision as u64))
            .await?
            .ok_or_else(|| Status::internal("the deployed revision is missing"))?;
        let components = self.composer.component_map().await?;
        let lowering = crate::services::compose::lower_with_components(&stored.composition, &components)
            .map_err(|diagnostic| Status::failed_precondition(diagnostic.message))?;
        let system_id = lowering.system_of.get(&profile.symbol_id).cloned().ok_or_else(|| {
            Status::failed_precondition(format!(
                "the deployed blueprint has no `{}` symbol",
                profile.symbol_id
            ))
        })?;
        let (_, repository) = self.database()?;
        let service = repository
            .resolve_active_native_service(&source.world_id, &system_id)
            .await
            .map_err(|error| Status::failed_precondition(error.to_string()))?;
        let bindings = service
            .native
            .configuration
            .pointer(&profile.bindings_pointer)
            .and_then(Value::as_object)
            .ok_or_else(|| Status::failed_precondition("the deployed service declares no bindings"))?;
        let binding_id = if request.binding_id.is_empty() {
            match bindings.keys().collect::<Vec<_>>().as_slice() {
                [only] => (*only).clone(),
                _ => return Err(Status::invalid_argument("choose a binding: the service has several")),
            }
        } else {
            request.binding_id.clone()
        };
        let binding = bindings.get(&binding_id).ok_or_else(|| {
            Status::invalid_argument(format!("the deployed service has no binding `{binding_id}`"))
        })?;
        if let Some(scope) = binding.get("execution_scope")
            && scope != &serde_json::json!({"visibility": "public"})
        {
            return Err(Status::failed_precondition(
                "missions currently run only on public-scope bindings",
            ));
        }
        let resource_key = profile
            .resource_key
            .iter()
            .map(|pointer| {
                binding
                    .pointer(pointer)
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .ok_or_else(|| {
                        Status::failed_precondition(format!(
                            "binding `{binding_id}` has no text at `{pointer}` to identify its resource"
                        ))
                    })
            })
            .collect::<Result<Vec<_>, _>>()?
            .join(":");

        let document = Value::Object(
            request
                .request
                .as_ref()
                .map(catalog::struct_to_json)
                .unwrap_or_default(),
        );
        let schema = ConfigurationSchema::compile(&profile.request_schema).map_err(internal)?;
        let violations = schema.violations(&document);
        if !violations.is_empty() {
            return Err(Status::invalid_argument(format!(
                "the request is invalid: {}",
                violations.iter().map(ToString::to_string).collect::<Vec<_>>().join("; ")
            )));
        }

        let scope = binding.pointer(&profile.input_scope).ok_or_else(|| {
            Status::failed_precondition(format!("binding `{binding_id}` declares no input scope"))
        })?;
        let input = self
            .objects()?
            .write_request(scope, &document, &profile.request_contract)
            .await?;

        Ok(NewMission {
            mission_id: Uuid::now_v7(),
            space_id: request.space_id.clone(),
            idempotency_key: request.request_key.clone(),
            composition_id: request.composition_id.clone(),
            composition_revision: source.revision,
            world_id: source.world_id,
            system_id,
            binding_id,
            resource_key,
            input,
            parameters: document,
            deadline_at: chrono::Utc::now()
                + chrono::Duration::seconds(i64::from(request.deadline_seconds)),
        })
    }
}

#[tonic::async_trait]
impl MissionService for MissionApi {
    async fn start_mission(
        &self,
        request: Request<StartMissionRequest>,
    ) -> Result<Response<Mission>, Status> {
        let request = request.into_inner();
        let new = self.prepare(&request).await?;
        let (store, _) = self.database()?;
        match store.accept(&new).await {
            Ok(Accepted::Created(mission) | Accepted::Replayed(mission)) => {
                self.respond(mission).await
            }
            Err(AcceptError::ResourceBusy { mission_id }) => Err(Status::failed_precondition(
                format!("receiver `{}` is in use by mission {mission_id}", new.resource_key),
            )),
            Err(AcceptError::KeyConflict) => Err(Status::already_exists(
                "this request key was already used for a different mission",
            )),
            Err(error) => Err(internal(error)),
        }
    }

    async fn get_mission(
        &self,
        request: Request<GetMissionRequest>,
    ) -> Result<Response<Mission>, Status> {
        let request = request.into_inner();
        let mission = self.load(&request.space_id, &request.mission_id).await?;
        self.respond(mission).await
    }

    async fn list_missions(
        &self,
        request: Request<ListMissionsRequest>,
    ) -> Result<Response<ListMissionsResponse>, Status> {
        let request = request.into_inner();
        let (store, _) = self.database()?;
        let limit = i64::from(request.limit.clamp(1, 100));
        let mut missions = Vec::new();
        for mission in store.list(&request.space_id, limit).await.map_err(internal)? {
            missions.push(mission_proto(&mission, &[]));
        }
        Ok(Response::new(ListMissionsResponse { missions }))
    }

    async fn cancel_mission(
        &self,
        request: Request<CancelMissionRequest>,
    ) -> Result<Response<Mission>, Status> {
        let request = request.into_inner();
        let id = mission_id(&request.mission_id)?;
        let (store, _) = self.database()?;
        let mission = store
            .request_cancel(&request.space_id, id)
            .await
            .map_err(internal)?
            .ok_or_else(|| Status::not_found("mission not found in this space"))?;
        self.respond(mission).await
    }

    async fn read_mission_evidence(
        &self,
        request: Request<ReadMissionEvidenceRequest>,
    ) -> Result<Response<ReadMissionEvidenceResponse>, Status> {
        let request = request.into_inner();
        let mission = self.load(&request.space_id, &request.mission_id).await?;
        let output = mission
            .outputs
            .as_ref()
            .and_then(|outputs| outputs.get(request.output_index as usize))
            .ok_or_else(|| Status::not_found("the mission has no such output"))?;
        let reference = typed_reference(output.contract.as_str(), &output.object);
        if output.object.media_type() != "application/json"
            || output.object.size_bytes() > MAXIMUM_EVIDENCE_BYTES
        {
            return Ok(Response::new(ReadMissionEvidenceResponse {
                output: Some(reference),
                content: Vec::new(),
                verified: false,
            }));
        }
        let bytes = self.objects()?.read_verified(&output.object).await?;
        Ok(Response::new(ReadMissionEvidenceResponse {
            output: Some(reference),
            content: bytes,
            verified: true,
        }))
    }
}

impl MissionApi {
    async fn load(&self, space_id: &str, id: &str) -> Result<StoredMission, Status> {
        let (store, _) = self.database()?;
        store
            .get(space_id, mission_id(id)?)
            .await
            .map_err(internal)?
            .ok_or_else(|| Status::not_found("mission not found in this space"))
    }
}

/// Per-bucket MinIO clients from the `MINIO_*` settings VAPI already uses.
pub struct MinioBuckets {
    endpoint: String,
    region: String,
    access_key: String,
    secret_key: String,
    allow_http: bool,
    buckets: Mutex<BTreeMap<String, Arc<dyn ObjectStore>>>,
}

impl MinioBuckets {
    /// Unreachable buckets, for tests that must fail before any read.
    #[cfg(test)]
    pub fn for_tests() -> Self {
        Self {
            endpoint: "http://127.0.0.1:1".into(),
            region: "us-east-1".into(),
            access_key: "test".into(),
            secret_key: "test".into(),
            allow_http: true,
            buckets: Mutex::new(BTreeMap::new()),
        }
    }

    pub fn from_env() -> Option<Self> {
        Some(Self {
            endpoint: std::env::var("MINIO_ENDPOINT").ok()?,
            region: std::env::var("MINIO_REGION").unwrap_or_else(|_| "us-east-1".into()),
            access_key: std::env::var("MINIO_ACCESS_KEY").ok()?,
            secret_key: std::env::var("MINIO_SECRET_KEY").ok()?,
            allow_http: std::env::var("MINIO_ALLOW_HTTP").is_ok_and(|value| value == "true"),
            buckets: Mutex::new(BTreeMap::new()),
        })
    }

    async fn bucket(&self, bucket: &str) -> Result<Arc<dyn ObjectStore>, Status> {
        let mut buckets = self.buckets.lock().await;
        if let Some(store) = buckets.get(bucket) {
            return Ok(Arc::clone(store));
        }
        let store: Arc<dyn ObjectStore> = Arc::new(
            AmazonS3Builder::new()
                .with_endpoint(&self.endpoint)
                .with_bucket_name(bucket)
                .with_region(&self.region)
                .with_access_key_id(&self.access_key)
                .with_secret_access_key(&self.secret_key)
                .with_allow_http(self.allow_http)
                .with_virtual_hosted_style_request(false)
                .build()
                .map_err(internal)?,
        );
        buckets.insert(bucket.to_owned(), Arc::clone(&store));
        Ok(store)
    }

    /// Writes the request document content-addressed inside the binding's
    /// input scope, so the service will accept it and a retry rewrites
    /// nothing.
    pub(crate) async fn write_request(
        &self,
        scope: &Value,
        document: &Value,
        contract: &valle_core::components::ContractId,
    ) -> Result<TypedObjectRef, Status> {
        let text = |field: &str| {
            scope
                .get(field)
                .and_then(Value::as_str)
                .ok_or_else(|| Status::failed_precondition(format!("input scope has no `{field}`")))
        };
        let (store_id, bucket, prefix) = (text("store_id")?, text("bucket")?, text("prefix")?);
        let bytes = serde_json::to_vec(document).map_err(internal)?;
        if bytes.len() > MAXIMUM_REQUEST_BYTES {
            return Err(Status::invalid_argument("the request document is too large"));
        }
        let digest = blake3::hash(&bytes).to_hex().to_string();
        let key = format!("{prefix}/requests/blake3/{digest}.json");
        let store = self.bucket(bucket).await?;
        match store
            .put_opts(
                &Path::parse(&key).map_err(internal)?,
                PutPayload::from(bytes.clone()),
                PutOptions {
                    mode: PutMode::Create,
                    ..Default::default()
                },
            )
            .await
        {
            Ok(_) | Err(object_store::Error::AlreadyExists { .. }) => {}
            Err(error) => {
                tracing::warn!(error = ?error, "could not write mission request");
                return Err(Status::unavailable("object storage is unavailable"));
            }
        }
        Ok(TypedObjectRef {
            contract: contract.clone(),
            object: ObjectRef::immutable(
                store_id,
                bucket,
                key,
                ContentDigest::blake3(digest).map_err(internal)?,
                bytes.len() as u64,
                "application/json",
            )
            .map_err(internal)?,
        })
    }

    pub(crate) async fn read_verified(&self, object: &ObjectRef) -> Result<Vec<u8>, Status> {
        let store = self.bucket(object.bucket()).await?;
        let bytes = store
            .get(&Path::parse(object.object_key()).map_err(internal)?)
            .await
            .map_err(|error| {
                tracing::warn!(error = ?error, "could not read mission evidence");
                Status::unavailable("the evidence object could not be read")
            })?
            .bytes()
            .await
            .map_err(internal)?
            .to_vec();
        let matches = bytes.len() as u64 == object.size_bytes()
            && match object.digest().algorithm() {
                DigestAlgorithm::Blake3 => {
                    blake3::hash(&bytes).to_hex().as_str() == object.digest().hex()
                }
                DigestAlgorithm::Sha256 => {
                    use sha2::Digest as _;
                    sha2::Sha256::digest(&bytes)
                        .iter()
                        .map(|byte| format!("{byte:02x}"))
                        .collect::<String>()
                        == object.digest().hex()
                }
            };
        if !matches {
            return Err(Status::data_loss(
                "the stored evidence does not match its recorded digest",
            ));
        }
        Ok(bytes)
    }
}

fn mission_id(value: &str) -> Result<Uuid, Status> {
    Uuid::parse_str(value).map_err(|_| Status::invalid_argument("invalid mission id"))
}

fn internal(error: impl std::fmt::Display) -> Status {
    tracing::error!(%error, "mission request failed");
    Status::internal("the mission request could not be completed")
}

fn timestamp(value: chrono::DateTime<chrono::Utc>) -> prost_types::Timestamp {
    prost_types::Timestamp {
        seconds: value.timestamp(),
        nanos: value.timestamp_subsec_nanos() as i32,
    }
}

pub(crate) fn typed_reference(contract: &str, object: &ObjectRef) -> TypedObjectReference {
    TypedObjectReference {
        contract: contract.to_owned(),
        object: Some(ImmutableObjectReference {
            store_id: object.store_id().to_owned(),
            bucket: object.bucket().to_owned(),
            object_key: object.object_key().to_owned(),
            digest_algorithm: match object.digest().algorithm() {
                DigestAlgorithm::Blake3 => "blake3",
                DigestAlgorithm::Sha256 => "sha256",
            }
            .into(),
            digest_hex: object.digest().hex().to_owned(),
            size_bytes: object.size_bytes(),
            media_type: object.media_type().to_owned(),
        }),
    }
}

fn mission_proto(mission: &StoredMission, events: &[valled::missions::MissionEvent]) -> Mission {
    Mission {
        mission_id: mission.mission_id.to_string(),
        space_id: mission.space_id.clone(),
        composition_id: mission.composition_id.clone(),
        composition_revision: mission.composition_revision as u64,
        world_id: mission.world_id.clone(),
        system_id: mission.system_id.clone(),
        binding_id: mission.binding_id.clone(),
        resource_key: mission.resource_key.clone(),
        state: mission.state.as_str().into(),
        detail: mission.detail.clone().unwrap_or_default(),
        terminal: mission.state.is_terminal(),
        created_at: Some(timestamp(mission.created_at)),
        deadline_at: Some(timestamp(mission.deadline_at)),
        updated_at: Some(timestamp(mission.updated_at)),
        finished_at: mission.finished_at.map(timestamp),
        cancel_requested: mission.cancel_requested_at.is_some(),
        job_id: mission.job_id.clone().unwrap_or_default(),
        execution_id: mission.execution_id.clone(),
        trace_id: mission.trace_id.clone(),
        request_object: Some(typed_reference(
            mission.input.contract.as_str(),
            &mission.input.object,
        )),
        request: mission
            .parameters
            .as_object()
            .map(catalog::json_to_struct),
        outputs: mission
            .outputs
            .iter()
            .flatten()
            .map(|output| typed_reference(output.contract.as_str(), &output.object))
            .collect(),
        events: events
            .iter()
            .map(|event| MissionEvent {
                sequence: event.sequence as u64,
                state: event.state.clone(),
                detail: event.detail.clone().unwrap_or_default(),
                occurred_at: Some(timestamp(event.occurred_at)),
            })
            .collect(),
    }
}
