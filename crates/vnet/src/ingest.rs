//! Durable JetStream ingestion of vproxy's capture references.
//!
//! This replaces the earlier ephemeral core-NATS subscription and chunk
//! assembler. vproxy streams bodies into immutable staged objects and
//! publishes a small reference only after the object is committed, so vnet
//! never reassembles chunks: it verifies a finished object. Delivery is
//! explicit-ACK; a reference is ACKed only after its receipt is persisted.

use std::time::Duration;

use anyhow::{Context, ensure};
use async_nats::jetstream::{
    self,
    consumer::{AckPolicy, PullConsumer, pull},
    stream,
};

use crate::config::HarvesterConfig;

pub async fn connect(config: &HarvesterConfig) -> anyhow::Result<jetstream::Context> {
    ensure!(
        config.nats_token_file.is_none() || config.nats_credentials_file.is_none(),
        "choose a NATS token file OR credentials file"
    );
    let mut options = async_nats::ConnectOptions::new().name("vnet");
    if let Some(path) = &config.nats_credentials_file {
        options = options
            .credentials_file(path)
            .await
            .context("load NATS credentials")?;
    } else if let Some(path) = &config.nats_token_file {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(path)?.permissions().mode();
        ensure!(
            mode & 0o077 == 0,
            "NATS token file must not be group/world accessible"
        );
        let token = std::fs::read_to_string(path)?.trim().to_owned();
        ensure!(!token.is_empty(), "empty NATS token file");
        options = options.token(token);
    } else {
        ensure!(
            config.allow_insecure_local
                && matches!(
                    config.nats_url.as_str(),
                    "nats://127.0.0.1:4222" | "nats://localhost:4222"
                ),
            "configure NATS credentials/token, or explicitly allow insecure loopback development"
        );
    }
    let client = options.connect(&config.nats_url).await.map_err(|_| {
        anyhow::anyhow!("NATS connection failed (endpoint and credentials omitted)")
    })?;
    let mut context = jetstream::new(client);
    context.set_timeout(Duration::from_secs(10));
    Ok(context)
}

fn stream_name(config: &HarvesterConfig, suffix: &str) -> String {
    format!(
        "VNET_{}_{suffix}",
        config.consumer_name.replace('-', "_").to_uppercase()
    )
}

pub async fn init_streams(js: &jetstream::Context, config: &HarvesterConfig) -> anyhow::Result<()> {
    config.validate()?;
    for (suffix, subject) in [
        ("CAPTURE", &config.capture_subject),
        ("RECEIPT", &config.receipt_subject),
        ("DLQ", &config.dead_letter_subject),
    ] {
        js.get_or_create_stream(stream::Config {
            name: stream_name(config, suffix),
            subjects: vec![subject.clone()],
            storage: stream::StorageType::File,
            discard: stream::DiscardPolicy::New,
            duplicate_window: Duration::from_secs(120),
            ..Default::default()
        })
        .await?;
        verify_stream(js, subject).await?;
    }
    Ok(())
}

/// vnet never provisions streams in `run`; it refuses ones that could lose data.
pub async fn verify_stream(
    js: &jetstream::Context,
    subject: &str,
) -> anyhow::Result<stream::Stream> {
    let name = js
        .stream_by_subject(subject)
        .await
        .context("no stream for subject")?;
    let stream = js.get_stream(name).await?;
    let config = &stream.cached_info().config;
    ensure!(
        config.storage == stream::StorageType::File
            && config.discard == stream::DiscardPolicy::New
            && config.max_age.is_zero()
            && config.retention != stream::RetentionPolicy::Interest,
        "stream for {subject} must be file-backed, discard-new, non-expiring and not interest-retained"
    );
    Ok(stream)
}

pub async fn consumer(
    js: &jetstream::Context,
    config: &HarvesterConfig,
) -> anyhow::Result<PullConsumer> {
    let stream = verify_stream(js, &config.capture_subject).await?;
    verify_stream(js, &config.receipt_subject).await?;
    verify_stream(js, &config.dead_letter_subject).await?;
    let consumer: PullConsumer = stream
        .get_or_create_consumer(
            &config.consumer_name,
            pull::Config {
                durable_name: Some(config.consumer_name.clone()),
                filter_subject: config.capture_subject.clone(),
                ack_policy: AckPolicy::Explicit,
                ack_wait: Duration::from_secs(config.ack_wait_seconds),
                max_deliver: -1,
                max_ack_pending: config.max_ack_pending,
                ..Default::default()
            },
        )
        .await?;
    let existing = &consumer.cached_info().config;
    ensure!(
        existing.ack_policy == AckPolicy::Explicit
            && existing.filter_subject == config.capture_subject,
        "existing vnet consumer is incompatible with durable capture delivery"
    );
    Ok(consumer)
}
