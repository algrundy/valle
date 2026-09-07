//! Local admin surface over the control plane's existing release registry.
//!
//! VGate is the component that validates and signs releases; this is the
//! handoff into Valled's own tables, so a release VGate produced can actually
//! be resolved when a system that `uses` it is scheduled. Nothing here
//! invents authority: `ComponentRelease::validate` still runs, and the
//! descriptor must already carry its VGate signature.

use std::path::Path;

use anyhow::Context as _;
use serde::Serialize;
use valle_core::releases::ComponentRelease;

use crate::{data::pgsql::postgres::PostgresRepository, service::ControlPlane};

use super::{ReleaseActivateArgs, ReleaseRegisterArgs};

/// Upper bound for one release document. Descriptors are references, not
/// payloads, so anything larger is a mistake rather than a large component.
pub const MAX_RELEASE_BYTES: usize = 1024 * 1024;

/// The stable JSON printed by `valled release register` / `activate`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReleaseReport {
    pub component_id: String,
    pub version: String,
    pub action: &'static str,
    pub descriptor_key: String,
    pub signing_key_id: String,
}

pub fn load_release(path: &Path) -> anyhow::Result<ComponentRelease> {
    let bytes = std::fs::read(path)
        .with_context(|| format!("could not read release file {}", path.display()))?;
    anyhow::ensure!(
        !bytes.is_empty(),
        "release file {} is empty",
        path.display()
    );
    anyhow::ensure!(
        bytes.len() <= MAX_RELEASE_BYTES,
        "release file {} is {} bytes; the limit is {MAX_RELEASE_BYTES} bytes",
        path.display(),
        bytes.len()
    );
    let release: ComponentRelease = serde_json::from_slice(&bytes)
        .with_context(|| format!("release file {} is not a ComponentRelease", path.display()))?;
    // Fail here, with the file name attached, rather than inside Postgres.
    release
        .validate()
        .with_context(|| format!("release file {} is not valid", path.display()))?;
    
    Ok(release)
}

pub async fn register(args: &ReleaseRegisterArgs) -> anyhow::Result<()> {
    let release = load_release(&args.file)?;
    let control = control_plane(&args.database_url).await?;
    control.register_release(&release).await?;

    if args.activate {
        control
            .activate_release(&release.component_id, &release.version)
            .await?;
    }

    println!(
        "{}",
        serde_json::to_string_pretty(&ReleaseReport {
            component_id: release.component_id.clone(),
            version: release.version.clone(),
            action: if args.activate {
                "registered_and_activated"
            } else {
                "registered"
            },
            descriptor_key: release.descriptor_ref.object.object_key().to_owned(),
            signing_key_id: release.descriptor_ref.signing_key_id.clone(),
        })?
    );
    Ok(())
}

pub async fn activate(args: &ReleaseActivateArgs) -> anyhow::Result<()> {
    let control = control_plane(&args.database_url).await?;
    control
        .activate_release(&args.component_id, &args.version)
        .await?;
    // Read it back: activation is only meaningful if the release resolves.
    let release = control
        .repository()
        .resolve_release(&args.component_id, None)
        .await?;
    anyhow::ensure!(
        release.version == args.version,
        "activation did not take effect; the active version is {}",
        release.version
    );

    println!(
        "{}",
        serde_json::to_string_pretty(&ReleaseReport {
            component_id: release.component_id.clone(),
            version: release.version.clone(),
            action: "activated",
            descriptor_key: release.descriptor_ref.object.object_key().to_owned(),
            signing_key_id: release.descriptor_ref.signing_key_id.clone(),
        })?
    );
    Ok(())
}

async fn control_plane(database_url: &str) -> anyhow::Result<ControlPlane> {
    let repository: PostgresRepository = super::connect(database_url).await?;
    Ok(ControlPlane::new(std::sync::Arc::new(repository)))
}
