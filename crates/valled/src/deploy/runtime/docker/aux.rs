use serde_json::Value;
use uuid::Uuid;

use crate::deploy::{names::resource_name, runtime::ExpectedInstance};

use super::proto::{
    LABEL_DEPLOYMENT, LABEL_MANAGED_BY, LABEL_PLAN_DIGEST, LABEL_REPLICA, LABEL_RUNNER,
    LABEL_WORLD, MANAGED_BY,
};

pub(crate) fn stream_does_not_exist(
    error: &async_nats::jetstream::context::GetStreamError,
) -> bool {
    use async_nats::jetstream::{ErrorCode, context::GetStreamErrorKind};
    matches!(
        error.kind(),
        GetStreamErrorKind::JetStream(error)
            if error.code() == 404 || error.error_code() == ErrorCode::STREAM_NOT_FOUND
    )
}

pub(crate) fn consumer_does_not_exist(
    error: &async_nats::jetstream::stream::ConsumerError,
) -> bool {
    use async_nats::jetstream::{ErrorCode, stream::ConsumerErrorKind};
    matches!(
        error.kind(),
        ConsumerErrorKind::JetStream(error)
            if error.code() == 404
                || error.error_code() == ErrorCode::CONSUMER_NOT_FOUND
                || error.error_code() == ErrorCode::CONSUMER_DOES_NOT_EXIST
    )
}

pub(crate) fn consumer_info_not_found(
    error: &async_nats::jetstream::context::ConsumerInfoError,
) -> bool {
    use async_nats::jetstream::context::ConsumerInfoErrorKind;
    matches!(
        error.kind(),
        ConsumerInfoErrorKind::NotFound | ConsumerInfoErrorKind::StreamNotFound
    )
}

pub(crate) fn verify_managed_labels(
    inspected: &Value,
    expected: &ExpectedInstance,
) -> Result<(), String> {
    let labels = inspected
        .get("Config")
        .and_then(|config| config.get("Labels"))
        .and_then(Value::as_object)
        .ok_or_else(|| "container has no readable ownership labels".to_owned())?;
    let deployment_id = expected.deployment_id.to_string();
    let replica = expected.replica.to_string();
    let mut required = vec![
        (LABEL_MANAGED_BY, MANAGED_BY),
        (LABEL_DEPLOYMENT, deployment_id.as_str()),
        (LABEL_WORLD, expected.world_id.as_str()),
        (LABEL_RUNNER, expected.runner_id.as_str()),
        (LABEL_REPLICA, replica.as_str()),
    ];
    if let Some(plan_digest) = expected.plan_digest.as_deref() {
        required.push((LABEL_PLAN_DIGEST, plan_digest));
    }
    for (name, wanted) in required {
        let actual = labels.get(name).and_then(Value::as_str);
        if actual != Some(wanted) {
            return Err(format!(
                "container ownership mismatch for label `{name}`: expected `{wanted}`, found `{}`",
                actual.unwrap_or("<missing>")
            ));
        }
    }
    Ok(())
}

// Deployment-scoped, like the NATS subjects/consumers in `deploy::names`:
// an active revision and a staged candidate for the same world can share a
// runner id, and both may be running containers at once, so the world id
// alone is not a safe uniqueness key for the container name.
pub fn container_name(deployment_id: Uuid, runner_id: &str, replica: u32) -> String {
    resource_name(&format!(
        "valle-{}-{runner_id}-{replica}",
        deployment_id.simple()
    ))
}
