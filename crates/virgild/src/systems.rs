use std::{collections::BTreeMap, sync::Arc};

use axum::{
    Json,
    body::Bytes,
    extract::{Path, State},
    http::StatusCode,
};
use object_store::{
    ObjectStore, ObjectStoreExt, PutMode, PutOptions, PutPayload, path::Path as ObjectPath,
};
use serde::{Deserialize, Serialize};
use sqlx::{PgPool, Row};
use uuid::Uuid;
use virlang::{CompileOptions, LanguageProfile, ManifestDeclaration, VirlangManifest};

#[derive(Clone)]
pub struct SystemService {
    pool: PgPool,
    objects: Arc<dyn ObjectStore>,
    bucket: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlobRef {
    pub bucket: String,
    pub key: String,
    pub blake3: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PublishedSubsystem {
    pub subsystem_id: String,
    pub source: BlobRef,
    pub manifest: BlobRef,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeployRequest {
    pub manifest_digest: String,
    pub tenant_id: String,
    pub target_cohort: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeploymentRequested {
    pub deployment_id: Uuid,
    pub manifest: BlobRef,
    pub tenant_id: String,
    pub target_cohort: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Topology {
    pub nodes: Vec<TopologyNode>,
    pub edges: Vec<TopologyEdge>,
    pub resources: Vec<ResourceOwner>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TopologyNode {
    pub id: String,
    pub kind: String,
    pub detail: serde_json::Value,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TopologyEdge {
    pub contract: String,
    pub producer: String,
    pub consumer: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResourceOwner {
    pub resource: String,
    pub owner_id: String,
    pub owner_kind: String,
}

impl SystemService {
    pub fn new(pool: PgPool, objects: Arc<dyn ObjectStore>, bucket: impl Into<String>) -> Self {
        Self {
            pool,
            objects,
            bucket: bucket.into(),
        }
    }

    pub async fn publish(&self, source: &[u8]) -> anyhow::Result<PublishedSubsystem> {
        let text = std::str::from_utf8(source)?;
        let manifest = virlang::compile(text, CompileOptions::system(LanguageProfile::Virgil))?;
        let subsystem_id = manifest
            .declarations
            .iter()
            .find_map(|d| match d {
                ManifestDeclaration::Subsystem(v) => Some(v.id.clone()),
                _ => None,
            })
            .ok_or_else(|| anyhow::anyhow!("source contains no subsystem"))?;
        let source_hex = blake3::hash(source).to_hex().to_string();
        let manifest_bytes = serde_json::to_vec(&manifest)?;
        let manifest_hex = blake3::hash(&manifest_bytes).to_hex().to_string();
        let source_ref = self
            .put(
                format!("virlang/blake3/{source_hex}.vir"),
                source,
                &source_hex,
            )
            .await?;
        let manifest_ref = self
            .put(
                format!("manifests/blake3/{manifest_hex}.json"),
                &manifest_bytes,
                &manifest_hex,
            )
            .await?;
        self.catalog(
            &subsystem_id,
            &manifest_hex,
            &source_ref,
            &manifest_ref,
            &manifest,
        )
        .await?;
        Ok(PublishedSubsystem {
            subsystem_id,
            source: source_ref,
            manifest: manifest_ref,
        })
    }

    async fn put(&self, key: String, bytes: &[u8], digest: &str) -> anyhow::Result<BlobRef> {
        let path = ObjectPath::parse(&key)?;
        let options = PutOptions {
            mode: PutMode::Create,
            ..Default::default()
        };
        if let Err(error) = self
            .objects
            .put_opts(&path, PutPayload::from(bytes.to_vec()), options)
            .await
        {
            match error {
                object_store::Error::AlreadyExists { .. } => {
                    let existing = self.objects.get(&path).await?.bytes().await?;
                    anyhow::ensure!(
                        existing.as_ref() == bytes,
                        "content-addressed object `{key}` already exists with different bytes"
                    );
                }
                error => return Err(error.into()),
            }
        }
        Ok(BlobRef {
            bucket: self.bucket.clone(),
            key,
            blake3: digest.into(),
            size_bytes: bytes.len() as u64,
        })
    }

    async fn catalog(
        &self,
        subsystem: &str,
        digest: &str,
        source: &BlobRef,
        manifest_ref: &BlobRef,
        manifest: &VirlangManifest,
    ) -> anyhow::Result<()> {
        let topology = topology(manifest);
        let mut tx = self.pool.begin().await?;
        sqlx::query("INSERT INTO system_manifests (digest,subsystem_id,source_bucket,source_key,source_digest,source_size,manifest_bucket,manifest_key,manifest_size,manifest) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10) ON CONFLICT (digest) DO NOTHING")
            .bind(digest).bind(subsystem).bind(&source.bucket).bind(&source.key).bind(&source.blake3).bind(source.size_bytes as i64).bind(&manifest_ref.bucket).bind(&manifest_ref.key).bind(manifest_ref.size_bytes as i64).bind(sqlx::types::Json(manifest)).execute(&mut *tx).await?;
        for node in topology.nodes {
            sqlx::query("INSERT INTO system_nodes VALUES ($1,$2,$3,$4,$5) ON CONFLICT DO NOTHING")
                .bind(digest)
                .bind(node.id)
                .bind(node.kind)
                .bind(subsystem)
                .bind(sqlx::types::Json(node.detail))
                .execute(&mut *tx)
                .await?;
        }
        for edge in topology.edges {
            sqlx::query("INSERT INTO system_edges VALUES ($1,$2,$3,$4) ON CONFLICT DO NOTHING")
                .bind(digest)
                .bind(edge.contract)
                .bind(edge.producer)
                .bind(edge.consumer)
                .execute(&mut *tx)
                .await?;
        }
        for owner in topology.resources {
            sqlx::query(
                "INSERT INTO system_resource_owners VALUES ($1,$2,$3,$4) ON CONFLICT DO NOTHING",
            )
            .bind(digest)
            .bind(owner.resource)
            .bind(owner.owner_id)
            .bind(owner.owner_kind)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn request_deploy(
        &self,
        request: DeployRequest,
    ) -> anyhow::Result<DeploymentRequested> {
        let row = sqlx::query("SELECT manifest_bucket,manifest_key,manifest_size FROM system_manifests WHERE digest=$1").bind(&request.manifest_digest).fetch_one(&self.pool).await?;
        let deployment_id = Uuid::now_v7();
        let manifest = BlobRef {
            bucket: row.try_get("manifest_bucket")?,
            key: row.try_get("manifest_key")?,
            blake3: request.manifest_digest.clone(),
            size_bytes: row.try_get::<i64, _>("manifest_size")? as u64,
        };
        let event = DeploymentRequested {
            deployment_id,
            manifest,
            tenant_id: request.tenant_id,
            target_cohort: request.target_cohort,
        };
        let mut tx = self.pool.begin().await?;
        sqlx::query("INSERT INTO system_deployments (id,manifest_digest,tenant_id,target_cohort) VALUES ($1,$2,$3,$4)").bind(deployment_id).bind(&request.manifest_digest).bind(&event.tenant_id).bind(&event.target_cohort).execute(&mut *tx).await?;
        sqlx::query("INSERT INTO control_outbox (id,subject,payload) VALUES ($1,$2,$3)")
            .bind(deployment_id)
            .bind("virgil.control.deployments.requested")
            .bind(sqlx::types::Json(&event))
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(event)
    }
}

pub async fn publish(
    State(service): State<SystemService>,
    body: Bytes,
) -> Result<(StatusCode, Json<PublishedSubsystem>), ApiError> {
    Ok((StatusCode::CREATED, Json(service.publish(&body).await?)))
}
pub async fn deploy(
    State(service): State<SystemService>,
    Json(request): Json<DeployRequest>,
) -> Result<(StatusCode, Json<DeploymentRequested>), ApiError> {
    Ok((
        StatusCode::ACCEPTED,
        Json(service.request_deploy(request).await?),
    ))
}
pub async fn get_topology(
    State(service): State<SystemService>,
    Path(digest): Path<String>,
) -> Result<Json<Topology>, ApiError> {
    let exists = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM system_manifests WHERE digest=$1)",
    )
    .bind(&digest)
    .fetch_one(&service.pool)
    .await?;
    if !exists {
        return Err(ApiError(anyhow::anyhow!(
            "manifest `{digest}` was not found"
        )));
    }
    let nodes = sqlx::query("SELECT node_id,node_kind,detail FROM system_nodes WHERE manifest_digest=$1 ORDER BY node_id")
        .bind(&digest).fetch_all(&service.pool).await?.into_iter().map(|row| -> Result<_, sqlx::Error> { Ok(TopologyNode { id: row.try_get("node_id")?, kind: row.try_get("node_kind")?, detail: row.try_get::<sqlx::types::Json<serde_json::Value>, _>("detail")?.0 }) }).collect::<Result<Vec<_>, _>>()?;
    let edges = sqlx::query("SELECT contract,producer,consumer FROM system_edges WHERE manifest_digest=$1 ORDER BY producer,consumer,contract")
        .bind(&digest).fetch_all(&service.pool).await?.into_iter().map(|row| -> Result<_, sqlx::Error> { Ok(TopologyEdge { contract: row.try_get("contract")?, producer: row.try_get("producer")?, consumer: row.try_get("consumer")? }) }).collect::<Result<Vec<_>, _>>()?;
    let resources = sqlx::query("SELECT resource,owner_id,owner_kind FROM system_resource_owners WHERE manifest_digest=$1 ORDER BY resource")
        .bind(&digest).fetch_all(&service.pool).await?.into_iter().map(|row| -> Result<_, sqlx::Error> { Ok(ResourceOwner { resource: row.try_get("resource")?, owner_id: row.try_get("owner_id")?, owner_kind: row.try_get("owner_kind")? }) }).collect::<Result<Vec<_>, _>>()?;
    Ok(Json(Topology {
        nodes,
        edges,
        resources,
    }))
}

pub struct ApiError(anyhow::Error);
impl From<anyhow::Error> for ApiError {
    fn from(value: anyhow::Error) -> Self {
        Self(value)
    }
}
impl From<sqlx::Error> for ApiError {
    fn from(value: sqlx::Error) -> Self {
        Self(value.into())
    }
}
impl axum::response::IntoResponse for ApiError {
    fn into_response(self) -> axum::response::Response {
        (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"error":self.0.to_string()})),
        )
            .into_response()
    }
}

pub fn topology(manifest: &VirlangManifest) -> Topology {
    let mut nodes = Vec::new();
    let mut producers = BTreeMap::<String, Vec<String>>::new();
    let mut consumers = BTreeMap::<String, Vec<String>>::new();
    let mut resources = Vec::new();
    for declaration in &manifest.declarations {
        match declaration {
            ManifestDeclaration::Subsystem(v) => {
                nodes.push(TopologyNode {
                    id: v.id.clone(),
                    kind: "subsystem".into(),
                    detail: serde_json::to_value(&v.plan).unwrap(),
                });
                for contract in &v.plan.external_inputs {
                    let id = format!("input:{}", contract.0);
                    nodes.push(TopologyNode {
                        id: id.clone(),
                        kind: "external_input".into(),
                        detail: serde_json::json!({"contract": contract.0}),
                    });
                    producers.entry(contract.0.clone()).or_default().push(id);
                }
                for contract in &v.plan.external_outputs {
                    let id = format!("output:{}", contract.0);
                    nodes.push(TopologyNode {
                        id: id.clone(),
                        kind: "external_output".into(),
                        detail: serde_json::json!({"contract": contract.0}),
                    });
                    consumers.entry(contract.0.clone()).or_default().push(id);
                }
            }
            ManifestDeclaration::Lane(v) => {
                nodes.push(TopologyNode {
                    id: v.id.clone(),
                    kind: "lane".into(),
                    detail: serde_json::to_value(&v.plan).unwrap(),
                });
                for c in &v.plan.emits {
                    producers.entry(c.0.clone()).or_default().push(v.id.clone());
                }
                for c in &v.plan.accepts {
                    consumers.entry(c.0.clone()).or_default().push(v.id.clone());
                }
            }
            ManifestDeclaration::Authority(v) => {
                nodes.push(TopologyNode {
                    id: v.id.clone(),
                    kind: "authority".into(),
                    detail: serde_json::to_value(&v.plan).unwrap(),
                });
                for c in &v.plan.emits {
                    producers.entry(c.0.clone()).or_default().push(v.id.clone());
                }
                for c in &v.plan.accepts {
                    consumers.entry(c.0.clone()).or_default().push(v.id.clone());
                }
                resources.push(ResourceOwner {
                    resource: v.plan.owns.clone(),
                    owner_id: v.id.clone(),
                    owner_kind: "authority".into(),
                });
            }
            ManifestDeclaration::Projector(v) => {
                nodes.push(TopologyNode {
                    id: v.id.clone(),
                    kind: "projector".into(),
                    detail: serde_json::to_value(&v.plan).unwrap(),
                });
                for c in &v.plan.accepts {
                    consumers.entry(c.0.clone()).or_default().push(v.id.clone());
                }
                resources.push(ResourceOwner {
                    resource: v.plan.owns.clone(),
                    owner_id: v.id.clone(),
                    owner_kind: "projector".into(),
                });
            }
            _ => {}
        }
    }
    let mut edges = Vec::new();
    for (contract, from) in producers {
        for producer in from {
            for consumer in consumers.get(&contract).into_iter().flatten() {
                edges.push(TopologyEdge {
                    contract: contract.clone(),
                    producer: producer.clone(),
                    consumer: consumer.clone(),
                });
            }
        }
    }
    Topology {
        nodes,
        edges,
        resources,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn topology_connects_contract_producers_to_consumers() {
        let source = r#"
component demo.component {
 implements: virgil:vact@1.0.0
 version: 1.0.0
 abi: virgil:vact@1.0.0
 accepts: [document.raw, fact.candidate]
 emits: [fact.candidate, fact.stable]
}
subsystem demo {
 version: 1.0.0
 document_types: [budget]
 external_inputs: [document.raw]
 external_outputs: [fact.stable]
 lanes: [extract, compile]
 scope: tenant
}
lane extract {
 subsystem: demo
 class: target
 engine: vact
 components: [demo.component@1.0.0]
 accepts: [document.raw]
 emits: [fact.candidate]
 minimum_replicas: 1
 maximum_replicas: 2
 concurrency: 1
 ordering: unordered
 audit_subject: virgil.audit.demo.extract
 audit_failure: required
}
lane compile {
 subsystem: demo
 class: enrichment
 engine: vact
 components: [demo.component@1.0.0]
 accepts: [fact.candidate]
 emits: [fact.stable]
 minimum_replicas: 1
 maximum_replicas: 1
 concurrency: 1
 ordering: unordered
 audit_subject: virgil.audit.demo.compile
 audit_failure: required
}
"#;
        let manifest =
            virlang::compile(source, CompileOptions::system(LanguageProfile::Virgil)).unwrap();
        let graph = topology(&manifest);
        assert!(
            graph
                .edges
                .iter()
                .any(|edge| edge.contract == "fact.candidate"
                    && edge.producer == "extract"
                    && edge.consumer == "compile")
        );
    }
}
