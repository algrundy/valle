mod common;

use std::sync::Arc;

use craft::{CandidateCatalog, CandidateCatalogActor};

use common::{candidate, private_context, public_context};
use proto::tenant::cand_po::CandidatePartitionObject;

#[tokio::test]
async fn candidate_lookup_is_bound_to_proto_tenant_context() -> anyhow::Result<()> {
    let acme = private_context("acme")?;
    let other = private_context("other")?;
    let catalog = CandidateCatalogActor::spawn();
    catalog.put(candidate("same", Arc::clone(&acme))).await?;
    assert!(catalog.get(&acme, "same").await?.is_some());
    assert!(catalog.get(&other, "same").await?.is_none());
    let public = public_context()?;
    assert!(catalog.get(public.as_ref(), "same").await?.is_none());
    Ok(())
}

#[tokio::test]
async fn identical_candidate_ids_can_exist_in_different_tenants() -> anyhow::Result<()> {
    let acme = private_context("acme")?;
    let other = private_context("other")?;
    let catalog = CandidateCatalogActor::spawn();
    catalog.put(candidate("same", Arc::clone(&acme))).await?;
    catalog.put(candidate("same", Arc::clone(&other))).await?;
    assert!(catalog.get(&acme, "same").await?.is_some());
    assert!(catalog.get(&other, "same").await?.is_some());
    Ok(())
}

#[test]
fn private_candidate_rejects_another_bucket() -> anyhow::Result<()> {
    let mut value = candidate("num", private_context("acme")?);
    Arc::make_mut(&mut value).objects = Arc::from([CandidatePartitionObject {
        bucket: "candidate-other".into(),
        object_key: "bad.parquet".into(),
        checksum_blake3: "abc".into(),
        rows: 1,
        bytes: 1,
    }]);
    assert!(value.validate().is_err());
    Ok(())
}

#[test]
fn empty_candidate_partition_is_rejected() -> anyhow::Result<()> {
    let mut value = candidate("num", public_context()?);
    Arc::make_mut(&mut value).objects = Arc::from([CandidatePartitionObject {
        bucket: "public-candidates".into(),
        object_key: "empty.parquet".into(),
        checksum_blake3: "abc".into(),
        rows: 0,
        bytes: 0,
    }]);
    assert!(value.validate().is_err());
    Ok(())
}
