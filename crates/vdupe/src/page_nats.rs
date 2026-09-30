//! JetStream adapters for page admission: authenticated submissions in,
//! admitted work out (via the outbox), vnet receipts and vproxy failures in.
use crate::{
    nats::{consumer, durable_stream, reject, retry_delivery},
    page::{LoadedPageAuthority, PageAuthority},
    postgres::FetchStore,
};
use anyhow::{Result, ensure};
use async_nats::jetstream::{self, consumer::PullConsumer, stream};
use futures_util::StreamExt;
use std::time::Duration;
use vcapture::{
    capture::{CaptureReceipt, FetchFailure},
    page::{MAX_SUBMISSION_BYTES, SIGNATURE_HEADER},
};

const MAX_RESULT_BYTES: usize = 256 * 1024;

fn stream_name(authority: &PageAuthority, suffix: &str) -> String {
    format!(
        "VDUPE_PAGE_{}_{}",
        authority.consumer_name.replace('-', "_").to_uppercase(),
        suffix
    )
}

/// Development helper: creates the streams vdupe's page path owns. The receipt
/// stream belongs to vnet (`vnet init-streams`) and is only verified here.
pub async fn init_page_streams(js: &jetstream::Context, authority: &PageAuthority) -> Result<()> {
    authority.validate()?;
    for (suffix, subject) in [
        ("SUBMIT", &authority.input_subject),
        ("WORK", &authority.work_subject),
        ("FAILURE", &authority.failure_subject),
        ("DLQ", &authority.dead_letter_subject),
    ] {
        js.get_or_create_stream(stream::Config {
            name: stream_name(authority, suffix),
            subjects: vec![subject.clone()],
            storage: stream::StorageType::File,
            discard: stream::DiscardPolicy::New,
            duplicate_window: Duration::from_secs(120),
            ..Default::default()
        })
        .await?;
        durable_stream(js, subject).await?;
    }
    Ok(())
}

pub async fn run_pages(
    store: FetchStore,
    authority: LoadedPageAuthority,
    js: jetstream::Context,
) -> Result<()> {
    let page = &authority.authority;
    page.validate()?;
    for subject in [
        &page.work_subject,
        &page.dead_letter_subject,
        &page.receipt_subject,
    ] {
        durable_stream(&js, subject).await?;
    }
    let submit = consumer(
        &js,
        &page.input_subject,
        &format!("{}-page-submit", page.consumer_name),
    )
    .await?;
    let receipts = consumer(
        &js,
        &page.receipt_subject,
        &format!("{}-page-receipt", page.consumer_name),
    )
    .await?;
    let failures = consumer(
        &js,
        &page.failure_subject,
        &format!("{}-page-failure", page.consumer_name),
    )
    .await?;
    tracing::info!(namespace = %page.namespace, "vdupe page admission ready");
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    tokio::select! {
        result = consume_submissions(&store, &authority, &js, submit) => result,
        result = consume_receipts(&store, page, &js, receipts) => result,
        result = consume_failures(&store, page, &js, failures) => result,
        result = relay_pages(&store, page, &js) => result,
        signal = tokio::signal::ctrl_c() => { signal?; Ok(()) }
        _ = terminate.recv() => Ok(()),
    }
}

async fn consume_submissions(
    store: &FetchStore,
    authority: &LoadedPageAuthority,
    js: &jetstream::Context,
    consumer: PullConsumer,
) -> Result<()> {
    let page = &authority.authority;
    let mut messages = consumer
        .stream()
        .max_messages_per_batch(8)
        .messages()
        .await?;
    while let Some(message) = messages.next().await {
        let message = message?;
        let prepared = (|| {
            ensure!(
                message.subject.as_str() == page.input_subject,
                "unexpected input subject"
            );
            ensure!(
                message.payload.len() <= MAX_SUBMISSION_BYTES,
                "submission too large"
            );
            let signature = message
                .headers
                .as_ref()
                .and_then(|headers| headers.get(SIGNATURE_HEADER))
                .map(|value| value.as_str());
            authority.prepare(&message.payload, signature)
        })();
        let prepared = match prepared {
            Ok(prepared) => prepared,
            Err(_) => {
                // The reason is deliberately generic: callers learn nothing about
                // which producer IDs exist or which check failed.
                reject(
                    js,
                    &page.dead_letter_subject,
                    &message,
                    "unauthenticated, unauthorized or invalid page submission",
                )
                .await?;
                continue;
            }
        };
        match store.admit_prepared_pages(&prepared).await {
            Ok(admission) => {
                message
                    .double_ack()
                    .await
                    .map_err(|e| anyhow::anyhow!(e.to_string()))?;
                tracing::info!(
                    inserted = admission.inserted,
                    duplicates = admission.duplicates,
                    "page submission committed"
                );
            }
            Err(_) => {
                tracing::warn!("page admission transaction failed; retrying delivery");
                retry_delivery(&message).await?;
            }
        }
    }
    anyhow::bail!("page submission consumer ended")
}

async fn consume_receipts(
    store: &FetchStore,
    page: &PageAuthority,
    js: &jetstream::Context,
    consumer: PullConsumer,
) -> Result<()> {
    let mut messages = consumer
        .stream()
        .max_messages_per_batch(16)
        .messages()
        .await?;
    while let Some(message) = messages.next().await {
        let message = message?;
        let receipt = (|| {
            ensure!(
                message.payload.len() <= MAX_RESULT_BYTES,
                "receipt too large"
            );
            let receipt: CaptureReceipt = serde_json::from_slice(&message.payload)?;
            receipt.validate()?;
            Ok(receipt)
        })();
        let receipt = match receipt {
            Ok(receipt) => receipt,
            Err(_) => {
                reject(
                    js,
                    &page.dead_letter_subject,
                    &message,
                    "invalid capture receipt",
                )
                .await?;
                continue;
            }
        };
        if receipt.namespace != page.namespace {
            // A shared receipt subject may serve other namespaces.
            message
                .ack()
                .await
                .map_err(|e| anyhow::anyhow!(e.to_string()))?;
            continue;
        }
        match store.complete_page(page, &receipt).await {
            Ok(changed) => {
                message
                    .double_ack()
                    .await
                    .map_err(|e| anyhow::anyhow!(e.to_string()))?;
                tracing::info!(
                    completed = changed,
                    capture_id = %receipt.capture_id,
                    "capture receipt committed (false = duplicate or unknown fetch)"
                );
            }
            Err(_) => {
                tracing::warn!("receipt database transaction failed; retrying delivery");
                retry_delivery(&message).await?;
            }
        }
    }
    anyhow::bail!("page receipt consumer ended")
}

async fn consume_failures(
    store: &FetchStore,
    page: &PageAuthority,
    js: &jetstream::Context,
    consumer: PullConsumer,
) -> Result<()> {
    let mut messages = consumer
        .stream()
        .max_messages_per_batch(16)
        .messages()
        .await?;
    while let Some(message) = messages.next().await {
        let message = message?;
        let failure = (|| {
            ensure!(
                message.payload.len() <= MAX_RESULT_BYTES,
                "failure too large"
            );
            let failure: FetchFailure = serde_json::from_slice(&message.payload)?;
            failure.validate()?;
            Ok(failure)
        })();
        let failure = match failure {
            Ok(failure) => failure,
            Err(_) => {
                reject(
                    js,
                    &page.dead_letter_subject,
                    &message,
                    "invalid fetch failure",
                )
                .await?;
                continue;
            }
        };
        match store.fail_page(page, &failure).await {
            Ok(changed) => {
                message
                    .double_ack()
                    .await
                    .map_err(|e| anyhow::anyhow!(e.to_string()))?;
                tracing::warn!(
                    recorded = changed,
                    code = ?failure.code,
                    capture_id = %failure.capture_id,
                    "terminal page fetch failure (false = stale, duplicate or already complete)"
                );
            }
            Err(_) => {
                tracing::warn!("failure database transaction failed; retrying delivery");
                retry_delivery(&message).await?;
            }
        }
    }
    anyhow::bail!("page failure consumer ended")
}

async fn relay_pages(
    store: &FetchStore,
    page: &PageAuthority,
    js: &jetstream::Context,
) -> Result<()> {
    loop {
        match store.relay_page_batch(page, js, 128).await {
            Ok(0) => tokio::time::sleep(Duration::from_millis(100)).await,
            Ok(_) => {}
            Err(_) => {
                tracing::warn!(
                    "page outbox publish failed; durable row retained for retry (check broker)"
                );
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }
    }
}
