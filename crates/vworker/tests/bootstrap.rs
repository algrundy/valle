use std::{collections::HashMap, path::PathBuf};

use async_trait::async_trait;
use bytes::Bytes;
use tokio::sync::RwLock;
use vworker::{PlanBlobStore, PlanObjectRef, WorkerBootstrap};

const PLAN: &str = include_str!("../examples/csv-worker.json");

#[derive(Default)]
struct Blobs(RwLock<HashMap<(String, String), Bytes>>);

#[async_trait]
impl PlanBlobStore for Blobs {
    async fn get(&self, object: &PlanObjectRef, maximum_bytes: usize) -> anyhow::Result<Bytes> {
        let value = self
            .0
            .read()
            .await
            .get(&(object.bucket.clone(), object.key.clone()))
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("object not found"))?;
        anyhow::ensure!(value.len() <= maximum_bytes, "object too large");
        Ok(value)
    }
}

fn bootstrap() -> WorkerBootstrap {
    WorkerBootstrap {
        plan_store: "primary".into(),
        plan_bucket: "virgil-plans".into(),
        plan_key: "deployments/csv/1.json".into(),
        expected_blake3: None,
        cache_root: PathBuf::from("cache"),
        health_file: PathBuf::from("health"),
    }
}

#[tokio::test]
async fn loads_and_pins_exact_plan_blob() -> anyhow::Result<()> {
    let blobs = Blobs::default();
    blobs.0.write().await.insert(
        ("virgil-plans".into(), "deployments/csv/1.json".into()),
        Bytes::from_static(PLAN.as_bytes()),
    );
    let digest = blake3::hash(PLAN.as_bytes()).to_hex().to_string();
    let bootstrap = WorkerBootstrap {
        expected_blake3: Some(digest.clone()),
        ..bootstrap()
    };

    let source = bootstrap.load_plan(&blobs).await?;
    assert_eq!(source.digest, digest);
    assert_eq!(source.plan.subsystem_id, "csv-transform");

    let mismatch = WorkerBootstrap {
        expected_blake3: Some("a".repeat(64)),
        ..bootstrap
    }
    .load_plan(&blobs)
    .await;
    assert!(mismatch.is_err());
    Ok(())
}

#[test]
fn rejects_unsafe_plan_locations_before_storage_access() {
    for key in ["../plan.json", "/plan.json", "plans//one.json"] {
        let candidate = WorkerBootstrap {
            plan_key: key.into(),
            ..bootstrap()
        };
        assert!(candidate.plan_object().is_err());
    }
    let wildcard_bucket = WorkerBootstrap {
        plan_bucket: "virgil-*".into(),
        ..bootstrap()
    };
    assert!(wildcard_bucket.plan_object().is_err());
}

#[tokio::test]
async fn rejects_empty_and_malformed_plan_blobs() -> anyhow::Result<()> {
    let blobs = Blobs::default();
    let key = ("virgil-plans".into(), "deployments/csv/1.json".into());
    blobs.0.write().await.insert(key.clone(), Bytes::new());
    assert!(bootstrap().load_plan(&blobs).await.is_err());
    blobs
        .0
        .write()
        .await
        .insert(key, Bytes::from_static(b"{not-json}"));
    assert!(bootstrap().load_plan(&blobs).await.is_err());
    Ok(())
}
