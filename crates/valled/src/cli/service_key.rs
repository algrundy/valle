//! `valled service-key generate` — a development age/X25519 identity for the
//! existing sealed-resource path.
//!
//! Valled seals service credentials to a *public* recipient
//! (`VALLED_SERVICE_RECIPIENT_KEYS_JSON`); the matching private identity
//! belongs only in the runtime Secret's `service-identity` key, which the
//! init container alone mounts. This writes that identity to a new file with
//! mode 0600 and prints the recipient. It never prints the private key.

use std::{io::Write as _, os::unix::fs::OpenOptionsExt as _, path::PathBuf};

use age::secrecy::ExposeSecret as _;
use anyhow::Context as _;
use clap::Args;

#[derive(Debug, Args)]
pub struct ServiceKeyArgs {
    /// Where to write the private identity; must not exist.
    #[arg(long, value_name = "PATH")]
    pub identity_file: PathBuf,
}

pub fn generate(args: &ServiceKeyArgs) -> anyhow::Result<()> {
    let identity = age::x25519::Identity::generate();
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&args.identity_file)
        .with_context(|| format!("could not create {}", args.identity_file.display()))?;
    writeln!(file, "{}", identity.to_string().expose_secret())?;
    file.sync_all()?;
    println!("{}", identity.to_public());
    Ok(())
}
