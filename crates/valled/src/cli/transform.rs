//! `valled transform register|activate|show` — the operator's handle on the
//! transform catalog.
//!
//! Registering is an operator action against Valled's own database, never a
//! job: work envelopes can select a transform id, but nothing a job carries
//! can add or change a definition. The exact file bytes are validated and
//! digested here, and those same bytes are what a transform service later
//! loads and re-verifies.

use std::{io::Read as _, path::Path};

use anyhow::Context as _;
use serde::Serialize;
use valle_core::services::{
    MAXIMUM_TRANSFORM_DEFINITION_BYTES, TransformNamespace, VerifiedTransformDefinition,
};

use crate::{
    data::pgsql::{
        pgpieces::transforms::TransformRegistrationOutcome, postgres::PostgresRepository,
    },
    proto::transform::TransformRevisionRecord,
};

use super::{
    TransformActivateArgs, TransformNamespaceArgs, TransformRegisterArgs, TransformShowArgs,
};

/// The stable JSON printed by `valled transform` commands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TransformReport {
    pub tenant_id: String,
    pub space_id: String,
    pub transform_id: String,
    pub revision: u32,
    pub digest: String,
    pub input_contract: String,
    pub output_contract: String,
    pub action: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub catalog_generation: Option<i64>,
}

impl TransformReport {
    fn new(
        record: &TransformRevisionRecord,
        action: &'static str,
        generation: Option<i64>,
    ) -> Self {
        Self {
            tenant_id: record.namespace.tenant_id.clone(),
            space_id: record.namespace.space_id.clone(),
            transform_id: record.reference.id.clone(),
            revision: record.reference.revision,
            digest: record.reference.digest.hex().to_owned(),
            input_contract: record.input_contract.as_str().to_owned(),
            output_contract: record.output_contract.as_str().to_owned(),
            action,
            catalog_generation: generation,
        }
    }
}

/// Reads at most one byte past the limit, so an oversized or endless file is
/// refused without being buffered, then validates the exact bytes.
pub fn load_definition(path: &Path) -> anyhow::Result<(Vec<u8>, VerifiedTransformDefinition)> {
    let file = std::fs::File::open(path)
        .with_context(|| format!("could not open transform file {}", path.display()))?;
    anyhow::ensure!(
        file.metadata()?.is_file(),
        "transform file {} is not a regular file",
        path.display()
    );
    let mut bytes = Vec::new();
    file.take(MAXIMUM_TRANSFORM_DEFINITION_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .with_context(|| format!("could not read transform file {}", path.display()))?;
    anyhow::ensure!(
        bytes.len() <= MAXIMUM_TRANSFORM_DEFINITION_BYTES,
        "transform file {} exceeds {MAXIMUM_TRANSFORM_DEFINITION_BYTES} bytes",
        path.display()
    );
    let verified = VerifiedTransformDefinition::parse(&bytes)
        .with_context(|| format!("transform file {} is not valid", path.display()))?;
    Ok((bytes, verified))
}

pub async fn register(args: &TransformRegisterArgs) -> anyhow::Result<()> {
    let (bytes, verified) = load_definition(&args.file)?;
    let namespace = namespace(&args.namespace)?;
    let repository = super::connect(&args.namespace.database_url).await?;
    let registration = repository
        .register_transform(&namespace, &bytes, &args.operator)
        .await?;
    let mut action = match registration.outcome {
        TransformRegistrationOutcome::Created => "registered",
        TransformRegistrationOutcome::Unchanged => "already_registered",
    };
    if args.activate {
        repository
            .activate_transform(
                &namespace,
                &verified.definition.id,
                verified.definition.revision,
                &args.operator,
            )
            .await?;
        action = "registered_and_activated";
    }
    let record = repository
        .resolve_transform_digest(&namespace, &registration.reference.digest)
        .await?;
    print(&repository, &record, action).await
}

pub async fn activate(args: &TransformActivateArgs) -> anyhow::Result<()> {
    let namespace = namespace(&args.namespace)?;
    let repository = super::connect(&args.namespace.database_url).await?;
    repository
        .activate_transform(
            &namespace,
            &args.transform_id,
            args.revision,
            &args.operator,
        )
        .await?;
    // Read it back: activation is only meaningful if it now resolves.
    let record = repository
        .resolve_active_transform(&namespace, &args.transform_id)
        .await?;
    anyhow::ensure!(
        record.reference.revision == args.revision,
        "activation did not take effect; the active revision is {}",
        record.reference.revision
    );
    print(&repository, &record, "activated").await
}

pub async fn show(args: &TransformShowArgs) -> anyhow::Result<()> {
    let namespace = namespace(&args.namespace)?;
    let repository = super::connect(&args.namespace.database_url).await?;
    let record = repository
        .resolve_active_transform(&namespace, &args.transform_id)
        .await?;
    print(&repository, &record, "active").await
}

async fn print(
    repository: &PostgresRepository,
    record: &TransformRevisionRecord,
    action: &'static str,
) -> anyhow::Result<()> {
    let generation = repository
        .transform_catalog_generation(&record.namespace)
        .await?;
    println!(
        "{}",
        serde_json::to_string_pretty(&TransformReport::new(record, action, generation))?
    );
    Ok(())
}

fn namespace(args: &TransformNamespaceArgs) -> anyhow::Result<TransformNamespace> {
    let namespace = TransformNamespace {
        tenant_id: args.tenant_id.clone(),
        space_id: args.space_id.clone(),
    };
    namespace.validate()?;
    Ok(namespace)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let path =
            std::env::temp_dir().join(format!("valled-transform-{}-{name}", uuid::Uuid::now_v7()));
        std::fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn a_definition_is_digested_over_its_exact_bytes() -> anyhow::Result<()> {
        let bytes = br#"{"schema_version":1,"id":"example-table","revision":1,"input_contract":"document","output_contract":"fact-candidate-v1","sql":"SELECT 1"}"#;
        let path = write("exact.json", bytes);
        let (loaded, verified) = load_definition(&path)?;
        assert_eq!(loaded, bytes);
        assert_eq!(verified.digest.hex(), blake3::hash(bytes).to_hex().as_str());
        std::fs::remove_file(path)?;
        Ok(())
    }

    #[test]
    fn oversized_and_unknown_field_definitions_are_refused() {
        let path = write(
            "large.json",
            &vec![b' '; MAXIMUM_TRANSFORM_DEFINITION_BYTES + 1],
        );
        let error = load_definition(&path).unwrap_err().to_string();
        assert!(error.contains("exceeds"), "{error}");
        std::fs::remove_file(path).unwrap();

        let path = write(
            "unknown.json",
            br#"{"schema_version":1,"id":"x","revision":1,"input_contract":"document","output_contract":"fact-candidate-v1","sql":"SELECT 1","source_url":"http://elsewhere"}"#,
        );
        assert!(load_definition(&path).is_err());
        std::fs::remove_file(path).unwrap();
    }
}
