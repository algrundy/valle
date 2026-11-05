//! Routed transform admission.
//!
//! Vroster's outbox publishes one `RoutedAdmission` for each routed job whose
//! target runs catalog transforms. This durable consumer admits it through
//! `ControlPlane::admit_routed`, which pins the definition revision atomically
//! with the job, and acknowledges only after that commit. Admission is
//! idempotent by the router's deterministic dispatch id, so a redelivered
//! result or a crash between commit and acknowledgment returns the job that
//! was admitted the first time instead of creating another.

use std::{sync::Arc, time::Duration};

use async_nats::jetstream::{
    AckKind,
    consumer::{AckPolicy, PullConsumer, pull::Config as PullConfig},
    stream::{DiscardPolicy, RetentionPolicy, StorageType},
};
use futures_util::StreamExt as _;
use tokio::sync::watch;
use valle_core::workflow::{RoutedAdmission, admission_subject};

use crate::{
    proto::{domain::DispatchJob, error::ControlPlaneError},
    service::ControlPlane,
};

pub const ADMISSIONS_STREAM: &str = "VALLE_ADMISSIONS";
pub const ADMISSIONS_SUBJECT_WILDCARD: &str = "valle.deployments.*.admissions";
pub const ADMISSIONS_CONSUMER: &str = "valled-admissions";
const MAXIMUM_ADMISSION_BYTES: usize = 900_000;
const RETRY_DELAY: Duration = Duration::from_secs(2);

/// A file-backed work queue with no expiry: an admission request waits for
/// Valled rather than being dropped while it is down.
pub async fn ensure_admission_topology(
    jetstream: &async_nats::jetstream::Context,
) -> anyhow::Result<PullConsumer> {
    let stream = jetstream
        .get_or_create_stream(async_nats::jetstream::stream::Config {
            name: ADMISSIONS_STREAM.to_owned(),
            subjects: vec![ADMISSIONS_SUBJECT_WILDCARD.to_owned()],
            retention: RetentionPolicy::WorkQueue,
            storage: StorageType::File,
            discard: DiscardPolicy::New,
            duplicate_window: Duration::from_secs(120),
            ..Default::default()
        })
        .await
        .map_err(|error| anyhow::anyhow!("could not create stream `{ADMISSIONS_STREAM}`: {error}"))?;
    stream
        .get_or_create_consumer(
            ADMISSIONS_CONSUMER,
            PullConfig {
                durable_name: Some(ADMISSIONS_CONSUMER.to_owned()),
                filter_subject: ADMISSIONS_SUBJECT_WILDCARD.to_owned(),
                ack_policy: AckPolicy::Explicit,
                ack_wait: Duration::from_secs(60),
                ..Default::default()
            },
        )
        .await
        .map_err(|error| {
            anyhow::anyhow!("could not create consumer `{ADMISSIONS_CONSUMER}`: {error}")
        })
}

#[derive(Debug, PartialEq, Eq)]
pub enum Disposition {
    /// Committed, or already committed by an earlier delivery.
    Acknowledge,
    /// Nothing was decided; deliver again.
    Retry,
    /// No delivery can succeed; stop redelivering.
    Reject(String),
}

/// Only an outcome that a later delivery cannot change is terminal. A missing
/// active revision may be fixed by an operator, and a database fault is
/// transient, so both are retried.
pub fn disposition(result: &Result<DispatchJob, ControlPlaneError>) -> Disposition {
    match result {
        Ok(_) => Disposition::Acknowledge,
        Err(
            error @ (ControlPlaneError::Invalid(_)
            | ControlPlaneError::Conflict(_)
            | ControlPlaneError::JobIdempotencyConflict { .. }
            | ControlPlaneError::IdempotencyConflict { .. }),
        ) => Disposition::Reject(error.to_string()),
        Err(_) => Disposition::Retry,
    }
}

/// Parses one request and checks that it arrived on its own deployment's
/// subject, so one deployment's router cannot file admissions for another.
pub fn parse_admission(subject: &str, payload: &[u8]) -> Result<RoutedAdmission, String> {
    if payload.len() > MAXIMUM_ADMISSION_BYTES {
        return Err("admission request exceeds the size limit".into());
    }
    let admission: RoutedAdmission = serde_json::from_slice(payload)
        .map_err(|_| "admission request is not a RoutedAdmission".to_owned())?;
    admission.validate().map_err(|error| error.to_string())?;
    if subject != admission_subject(&admission.workflow.plan.deployment_id) {
        return Err("admission request arrived on another deployment's subject".into());
    }
    Ok(admission)
}

pub struct AdmissionConsumer {
    consumer: PullConsumer,
    control: Arc<ControlPlane>,
}

impl AdmissionConsumer {
    pub fn new(consumer: PullConsumer, control: Arc<ControlPlane>) -> Self {
        Self { consumer, control }
    }

    pub async fn run(&self, mut shutdown: watch::Receiver<bool>) -> anyhow::Result<()> {
        let mut messages = self.consumer.messages().await?;
        loop {
            tokio::select! {
                message = messages.next() => {
                    let Some(message) = message else {
                        anyhow::bail!("admission consumer ended");
                    };
                    match message {
                        Ok(message) => self.handle(&message).await,
                        Err(error) => tracing::warn!(%error, "admission consumer stream error"),
                    }
                }
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() { return Ok(()); }
                }
            }
        }
    }

    async fn handle(&self, message: &async_nats::jetstream::Message) {
        let outcome = match parse_admission(&message.subject, &message.payload) {
            Err(reason) => Disposition::Reject(reason),
            Ok(admission) => {
                let route_id = admission.route_id.clone();
                let dispatch_id = admission.dispatch_id.clone();
                let result = self.control.admit_routed(admission).await;
                if let Ok(job) = &result {
                    tracing::info!(%route_id, %dispatch_id, job_id = %job.envelope.job.id, "admitted routed transform job");
                }
                disposition(&result)
            }
        };
        let acknowledged = match outcome {
            Disposition::Acknowledge => message.ack().await,
            Disposition::Retry => message.ack_with(AckKind::Nak(Some(RETRY_DELAY))).await,
            Disposition::Reject(reason) => {
                tracing::error!(subject = %message.subject, %reason, "rejected routed admission");
                message.ack_with(AckKind::Term).await
            }
        };
        if let Err(error) = acknowledged {
            // The admission itself is durable; redelivery replays it.
            tracing::warn!(%error, "admission acknowledgment failed");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_outcomes_a_redelivery_cannot_change_are_terminal() {
        assert_eq!(
            disposition(&Err(ControlPlaneError::TransformUnavailable("none active".into()))),
            Disposition::Retry
        );
        assert_eq!(
            disposition(&Err(ControlPlaneError::Internal(anyhow::anyhow!("db")))),
            Disposition::Retry
        );
        assert!(matches!(
            disposition(&Err(ControlPlaneError::Invalid("route".into()))),
            Disposition::Reject(_)
        ));
        assert!(matches!(
            disposition(&Err(ControlPlaneError::JobIdempotencyConflict {
                binding_id: "b".into(),
                key: "k".into()
            })),
            Disposition::Reject(_)
        ));
    }

    #[test]
    fn malformed_or_misfiled_requests_are_refused() {
        assert!(parse_admission("valle.deployments.x.admissions", b"{}").is_err());
        assert!(
            parse_admission(
                "valle.deployments.x.admissions",
                &vec![b' '; MAXIMUM_ADMISSION_BYTES + 1]
            )
            .is_err()
        );
    }
}
