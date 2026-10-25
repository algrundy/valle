//! Durable candidate/result consumers and an independently retrying outbox relay.
use crate::{
    fetch::{Authority, FetchBatch, MAX_ENVELOPE_BYTES},
    postgres::FetchStore,
};
use anyhow::{Context, Result, ensure};
use async_nats::jetstream::{
    self,
    consumer::{AckPolicy, PullConsumer, pull},
    stream,
};
use futures_util::StreamExt;
use std::time::Duration;
use valle_core::transport::ResultEnvelope;

pub async fn connect(
    url: &str,
    credentials_file: Option<&str>,
    token: Option<String>,
    allow_insecure_local: bool,
) -> Result<jetstream::Context> {
    ensure!(
        credentials_file.is_none() || token.is_none(),
        "choose credentials file OR NATS token"
    );
    let mut options = async_nats::ConnectOptions::new().name("vdupe");
    if let Some(path) = credentials_file {
        options = options
            .credentials_file(path)
            .await
            .context("load NATS credentials")?;
    } else if let Some(token) = token {
        ensure!(!token.is_empty(), "empty NATS token");
        options = options.token(token);
    } else {
        ensure!(
            allow_insecure_local
                && matches!(url, "nats://127.0.0.1:4222" | "nats://localhost:4222"),
            "configure NATS credentials/token, or explicitly allow insecure loopback development"
        );
    }
    let client = options.connect(url).await.map_err(|_| {
        anyhow::anyhow!("NATS connection failed (endpoint and credentials omitted)")
    })?;
    let mut context = jetstream::new(client);
    context.set_timeout(Duration::from_secs(10));
    Ok(context)
}

/// Explicit development setup. Production provisioning may instead supply
/// streams with these properties; the service never silently creates streams.
pub async fn init_streams(js: &jetstream::Context, authority: &Authority) -> Result<()> {
    authority.validate()?;
    for (suffix, subject) in [
        ("FETCH", &authority.input_subject),
        ("WORK", &authority.work_subject),
        ("RESULT", &authority.result_subject),
        ("DLQ", &authority.dead_letter_subject),
    ] {
        let name = format!(
            "VDUPE_{}_{}",
            authority.consumer_name.replace('-', "_").to_uppercase(),
            suffix
        );
        js.get_or_create_stream(stream::Config {
            name,
            subjects: vec![subject.clone()],
            storage: stream::StorageType::File,
            discard: stream::DiscardPolicy::New,
            ..Default::default()
        })
        .await?;
        durable_stream(js, subject).await?;
    }
    Ok(())
}

pub(crate) async fn durable_stream(
    js: &jetstream::Context,
    subject: &str,
) -> Result<stream::Stream> {
    let name = js.stream_by_subject(subject).await?;
    let stream = js.get_stream(name).await?;
    let config = &stream.cached_info().config;
    ensure!(
        config.storage == stream::StorageType::File,
        "vdupe requires file-backed streams"
    );
    ensure!(
        config.max_age.is_zero() && config.discard == stream::DiscardPolicy::New,
        "vdupe streams must retain pending messages without expiry or discard-old eviction"
    );
    ensure!(
        config.retention != stream::RetentionPolicy::Interest,
        "interest retention can discard unconsumed work"
    );
    Ok(stream)
}

pub(crate) async fn consumer(
    js: &jetstream::Context,
    subject: &str,
    name: &str,
) -> Result<PullConsumer> {
    let stream = durable_stream(js, subject).await?;
    let consumer: PullConsumer = stream
        .get_or_create_consumer(
            name,
            pull::Config {
                durable_name: Some(name.to_owned()),
                filter_subject: subject.to_owned(),
                ack_policy: AckPolicy::Explicit,
                ack_wait: Duration::from_secs(60),
                max_deliver: -1,
                max_ack_pending: 64,
                ..Default::default()
            },
        )
        .await?;
    let config = &consumer.cached_info().config;
    ensure!(
        config.ack_policy == AckPolicy::Explicit
            && config.filter_subject == subject
            && config.max_deliver == -1
            && config.deliver_policy == jetstream::consumer::DeliverPolicy::All,
        "existing consumer configuration is incompatible with durable vdupe delivery"
    );
    Ok(consumer)
}

pub async fn run(store: FetchStore, authority: Authority, js: jetstream::Context) -> Result<()> {
    authority.validate()?;
    durable_stream(&js, &authority.work_subject).await?;
    durable_stream(&js, &authority.dead_letter_subject).await?;
    let fetch_consumer = consumer(
        &js,
        &authority.input_subject,
        &format!("{}-fetch", authority.consumer_name),
    )
    .await?;
    let result_consumer = consumer(
        &js,
        &authority.result_subject,
        &format!("{}-result", authority.consumer_name),
    )
    .await?;
    tracing::info!(namespace = %authority.namespace, "vdupe ready");
    tokio::select! {
        result = consume_fetches(&store, &authority, &js, fetch_consumer) => result,
        result = consume_results(&store, &authority, &js, result_consumer) => result,
        result = relay(&store, &authority, &js) => result,
        signal = tokio::signal::ctrl_c() => { signal?; Ok(()) }
    }
}

pub(crate) async fn reject(
    js: &jetstream::Context,
    dead_letter_subject: &str,
    message: &jetstream::Message,
    reason: &str,
) -> Result<()> {
    // Preserve poison payloads as bytes, never log input bodies or credentials.
    // Cap payload to keep an oversized input from permanently blocking the DLQ.
    let info = message.info().map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let id = format!("vdupe-reject-{}-{}", info.stream, info.stream_sequence);
    let mut headers = async_nats::HeaderMap::new();
    headers.insert("Nats-Msg-Id", id.as_str());
    let payload = serde_json::to_vec(&serde_json::json!({
        "schema_version": 1, "reason": reason, "source_subject": message.subject.as_str(),
        "source_stream": info.stream, "source_sequence": info.stream_sequence,
        "payload_prefix": &message.payload[..message.payload.len().min(16_384)],
        "payload_bytes": message.payload.len(),
        "payload_blake3": blake3::hash(&message.payload).to_hex().to_string()
    }))?;
    js.publish_with_headers(dead_letter_subject.to_owned(), headers, payload.into())
        .await?
        .await?;
    message
        .ack_with(jetstream::AckKind::Term)
        .await
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    tracing::warn!(
        source_sequence = info.stream_sequence,
        reason,
        "vdupe rejected envelope"
    );
    Ok(())
}

pub(crate) async fn retry_delivery(message: &jetstream::Message) -> Result<()> {
    message
        .ack_with(jetstream::AckKind::Nak(Some(Duration::from_secs(5))))
        .await
        .map_err(|e| anyhow::anyhow!(e.to_string()))
}

async fn consume_fetches(
    store: &FetchStore,
    authority: &Authority,
    js: &jetstream::Context,
    consumer: PullConsumer,
) -> Result<()> {
    let mut messages = consumer
        .stream()
        .max_messages_per_batch(8)
        .messages()
        .await?;
    while let Some(message) = messages.next().await {
        let message = message?;
        let prepared = (|| -> Result<_> {
            ensure!(
                message.subject.as_str() == authority.input_subject,
                "unexpected input subject"
            );
            ensure!(
                message.payload.len() <= MAX_ENVELOPE_BYTES,
                "fetch envelope too large"
            );
            let batch: FetchBatch =
                serde_json::from_slice(&message.payload).context("invalid fetch envelope")?;
            batch.prepare(authority)
        })();
        let prepared = match prepared {
            Ok(prepared) => prepared,
            Err(_) => {
                reject(
                    js,
                    &authority.dead_letter_subject,
                    &message,
                    "invalid or unauthorized fetch batch",
                )
                .await?;
                continue;
            }
        };
        match store.admit_prepared(&prepared).await {
            Ok(admission) => {
                // A crash or ack failure here only redelivers already committed keys.
                message
                    .double_ack()
                    .await
                    .map_err(|e| anyhow::anyhow!(e.to_string()))?;
                tracing::info!(
                    inserted = admission.inserted,
                    duplicates = admission.duplicates,
                    "fetch batch committed"
                );
            }
            Err(_) => {
                tracing::warn!("fetch database transaction failed; retrying delivery");
                retry_delivery(&message).await?;
            }
        }
    }
    anyhow::bail!("fetch consumer ended")
}

async fn consume_results(
    store: &FetchStore,
    authority: &Authority,
    js: &jetstream::Context,
    consumer: PullConsumer,
) -> Result<()> {
    let mut messages = consumer
        .stream()
        .max_messages_per_batch(8)
        .messages()
        .await?;
    while let Some(message) = messages.next().await {
        let message = message?;
        let result = (|| -> Result<ResultEnvelope> {
            ensure!(
                message.subject.as_str() == authority.result_subject,
                "unexpected result subject"
            );
            ensure!(
                message.payload.len() <= MAX_ENVELOPE_BYTES,
                "result envelope too large"
            );
            let result: ResultEnvelope = serde_json::from_slice(&message.payload)?;
            ensure!(
                result.schema_version == 1
                    && result.system_id == authority.system_id
                    && result.tram_id == authority.tram_id
                    && result.binding_id == authority.binding_id,
                "result outside authority"
            );
            ensure!(
                !result.outputs.is_empty()
                    && result
                        .outputs
                        .iter()
                        .all(|o| o.contract == authority.output_contract),
                "invalid completion outputs"
            );
            Ok(result)
        })();
        let result = match result {
            Ok(result) => result,
            Err(_) => {
                reject(
                    js,
                    &authority.dead_letter_subject,
                    &message,
                    "invalid or unauthorized result envelope",
                )
                .await?;
                continue;
            }
        };
        match store.complete(authority, &result).await {
            Ok(changed) => {
                message
                    .double_ack()
                    .await
                    .map_err(|e| anyhow::anyhow!(e.to_string()))?;
                tracing::info!(
                    completed = changed,
                    "fetch result committed (false = duplicate, unknown or superseded job)"
                );
            }
            Err(_) => {
                tracing::warn!("result database transaction failed; retrying delivery");
                retry_delivery(&message).await?;
            }
        }
    }
    anyhow::bail!("result consumer ended")
}

async fn relay(store: &FetchStore, authority: &Authority, js: &jetstream::Context) -> Result<()> {
    loop {
        match store.relay_one(authority, js).await {
            Ok(true) => {}
            Ok(false) => tokio::time::sleep(Duration::from_millis(200)).await,
            Err(_) => {
                tracing::warn!(
                    "outbox publish failed; durable row retained for retry (check broker and pinned route)"
                );
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        }
    }
}
