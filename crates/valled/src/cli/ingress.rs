//! `valled dev-ingress` — DEVELOPMENT ingress for operator-held files.
//!
//! This is not VAPI's upload path and not Vwriter. It exists so a local
//! operator can place one verified original into Valle's object store and get
//! the immutable `TypedObjectRef` that `valled schedule` accepts, without
//! hand-computing digests:
//!
//! - `upload` checks the file against an expected SHA-256 (the identity the
//!   operator's source system already holds), writes it with create-only
//!   semantics under a content-addressed key, reads the stored bytes back,
//!   verifies size, SHA-256 and BLAKE3, and prints the reference.
//! - `verify` fetches any `ObjectRef`, verifies its size and digest, and can
//!   save the verified bytes.
//!
//! Credentials come from the same `MINIO_*` environment the daemon uses and
//! are never printed.

use std::path::{Path, PathBuf};

use anyhow::Context as _;
use clap::{Args, Subcommand};
use object_store::{
    ObjectStore, ObjectStoreExt as _, PutMode, PutOptions, PutPayload, aws::AmazonS3Builder,
    path::Path as StorePath,
};
use serde::Serialize;
use sha2::Digest as _;
use valle_core::{
    components::ContractId,
    jobs::TypedObjectRef,
    objects::{ContentDigest, DigestAlgorithm, ObjectRef},
};

/// Largest file this development path will move in one request.
pub const MAX_INGRESS_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Debug, Subcommand)]
pub enum IngressCommand {
    /// Upload one verified local file and print its immutable TypedObjectRef.
    Upload(UploadArgs),
    /// Fetch an ObjectRef and verify its bytes; optionally save them.
    Verify(VerifyArgs),
}

#[derive(Debug, Args)]
pub struct StoreArgs {
    #[arg(long, env = "MINIO_ENDPOINT", default_value = "http://127.0.0.1:9000")]
    pub endpoint: String,
    #[arg(long, env = "MINIO_REGION", default_value = "us-east-1")]
    pub region: String,
    #[arg(long, env = "MINIO_ACCESS_KEY", hide_env_values = true)]
    pub access_key: String,
    #[arg(long, env = "MINIO_SECRET_KEY", hide_env_values = true)]
    pub secret_key: String,
    #[arg(long, env = "MINIO_ALLOW_HTTP", default_value_t = false)]
    pub allow_http: bool,
    /// The store id Valle object references use for this MinIO.
    #[arg(long, default_value = "primary")]
    pub store_id: String,
}

#[derive(Debug, Args)]
pub struct UploadArgs {
    /// Local file to upload.
    #[arg(long, value_name = "PATH")]
    pub file: PathBuf,
    /// SHA-256 the file must have before anything is uploaded.
    #[arg(long, value_name = "HEX")]
    pub expect_sha256: String,
    #[arg(long)]
    pub bucket: String,
    /// Key prefix; the key becomes `<prefix>/blake3/<hex><extension>`.
    #[arg(long)]
    pub prefix: String,
    /// Key extension, e.g. `.pdf`.
    #[arg(long, default_value = "")]
    pub extension: String,
    #[arg(long)]
    pub media_type: String,
    /// Contract for the printed TypedObjectRef.
    #[arg(long)]
    pub contract: String,
    #[command(flatten)]
    pub store: StoreArgs,
}

#[derive(Debug, Args)]
pub struct VerifyArgs {
    /// JSON file holding an ObjectRef, or a TypedObjectRef (its `object`).
    #[arg(long, value_name = "PATH")]
    pub reference: PathBuf,
    /// Write the verified bytes here (must not exist).
    #[arg(long, value_name = "PATH")]
    pub save: Option<PathBuf>,
    #[command(flatten)]
    pub store: StoreArgs,
}

#[derive(Debug, Serialize)]
struct UploadReport {
    ingress: &'static str,
    source_file: String,
    sha256: String,
    uploaded: bool,
    verified_after_upload: bool,
    typed_object_ref: TypedObjectRef,
}

#[derive(Debug, Serialize)]
struct VerifyReport {
    object: ObjectRef,
    sha256: String,
    verified: bool,
    saved_to: Option<String>,
}

pub async fn run(command: &IngressCommand) -> anyhow::Result<()> {
    match command {
        IngressCommand::Upload(args) => upload(args).await,
        IngressCommand::Verify(args) => verify(args).await,
    }
}

fn store(args: &StoreArgs, bucket: &str) -> anyhow::Result<impl ObjectStore> {
    Ok(AmazonS3Builder::new()
        .with_endpoint(&args.endpoint)
        .with_bucket_name(bucket)
        .with_region(&args.region)
        .with_access_key_id(&args.access_key)
        .with_secret_access_key(&args.secret_key)
        .with_allow_http(args.allow_http)
        .with_virtual_hosted_style_request(false)
        .build()?)
}

fn sha256_hex(bytes: &[u8]) -> String {
    sha2::Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

async fn read_bounded(path: &Path) -> anyhow::Result<Vec<u8>> {
    let metadata = tokio::fs::metadata(path)
        .await
        .with_context(|| format!("could not read {}", path.display()))?;
    anyhow::ensure!(
        metadata.is_file() && metadata.len() > 0 && metadata.len() <= MAX_INGRESS_BYTES,
        "{} is not a regular file between 1 byte and {MAX_INGRESS_BYTES} bytes",
        path.display()
    );
    Ok(tokio::fs::read(path).await?)
}

/// Downloads `object` and checks size and digest, whatever its algorithm.
async fn fetch_verified(store: &dyn ObjectStore, object: &ObjectRef) -> anyhow::Result<Vec<u8>> {
    anyhow::ensure!(
        object.size_bytes() <= MAX_INGRESS_BYTES,
        "object is larger than this tool will fetch"
    );
    let bytes = store
        .get(&StorePath::parse(object.object_key())?)
        .await
        .with_context(|| format!("could not read {}/{}", object.bucket(), object.object_key()))?
        .bytes()
        .await?;
    anyhow::ensure!(
        bytes.len() as u64 == object.size_bytes(),
        "stored size {} does not match the reference size {}",
        bytes.len(),
        object.size_bytes()
    );
    let actual = match object.digest().algorithm() {
        DigestAlgorithm::Blake3 => blake3::hash(&bytes).to_hex().to_string(),
        DigestAlgorithm::Sha256 => sha256_hex(&bytes),
    };
    anyhow::ensure!(
        actual == object.digest().hex(),
        "stored bytes do not match the reference digest"
    );
    Ok(bytes.to_vec())
}

async fn upload(args: &UploadArgs) -> anyhow::Result<()> {
    let expected = args.expect_sha256.to_ascii_lowercase();
    anyhow::ensure!(
        expected.len() == 64 && expected.bytes().all(|b| b.is_ascii_hexdigit()),
        "--expect-sha256 must be 64 hex characters"
    );
    let contract = ContractId::declared(&args.contract)?;
    let bytes = read_bounded(&args.file).await?;
    let sha256 = sha256_hex(&bytes);
    anyhow::ensure!(
        sha256 == expected,
        "{} has SHA-256 {sha256}, not the expected {expected}; nothing was uploaded",
        args.file.display()
    );
    let blake3 = blake3::hash(&bytes).to_hex().to_string();
    let prefix = args.prefix.trim_matches('/');
    let key = format!("{prefix}/blake3/{blake3}{}", args.extension);
    let object = ObjectRef::immutable(
        &args.store.store_id,
        &args.bucket,
        key.clone(),
        ContentDigest::blake3(blake3)?,
        bytes.len() as u64,
        &args.media_type,
    )?;
    let store = store(&args.store, &args.bucket)?;
    let uploaded = match store
        .put_opts(
            &StorePath::parse(&key)?,
            PutPayload::from(bytes),
            PutOptions {
                mode: PutMode::Create,
                ..Default::default()
            },
        )
        .await
    {
        Ok(_) => true,
        // Content-addressed: an existing object is accepted only if the
        // read-back below proves it holds these exact bytes.
        Err(object_store::Error::AlreadyExists { .. }) => false,
        Err(error) => return Err(error.into()),
    };
    let stored = fetch_verified(&store, &object).await?;
    anyhow::ensure!(
        sha256_hex(&stored) == sha256,
        "stored bytes do not match the source SHA-256"
    );
    println!(
        "{}",
        serde_json::to_string_pretty(&UploadReport {
            ingress: "development-operator-ingress (not VAPI, not Vwriter)",
            source_file: args.file.display().to_string(),
            sha256,
            uploaded,
            verified_after_upload: true,
            typed_object_ref: TypedObjectRef { contract, object },
        })?
    );
    Ok(())
}

async fn verify(args: &VerifyArgs) -> anyhow::Result<()> {
    let raw = tokio::fs::read(&args.reference).await?;
    let value: serde_json::Value = serde_json::from_slice(&raw)?;
    let object: ObjectRef = match value.get("object") {
        Some(inner) => serde_json::from_value(inner.clone())?,
        None => serde_json::from_value(value)?,
    };
    let store = store(&args.store, object.bucket())?;
    let bytes = fetch_verified(&store, &object).await?;
    let saved_to = match &args.save {
        Some(path) => {
            use tokio::io::AsyncWriteExt as _;
            let mut file = tokio::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path)
                .await
                .with_context(|| format!("could not create {}", path.display()))?;
            file.write_all(&bytes).await?;
            file.sync_all().await?;
            Some(path.display().to_string())
        }
        None => None,
    };
    println!(
        "{}",
        serde_json::to_string_pretty(&VerifyReport {
            sha256: sha256_hex(&bytes),
            object,
            verified: true,
            saved_to,
        })?
    );
    Ok(())
}
