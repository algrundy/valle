use std::{sync::Arc, time::Duration};

use anyhow::{Context, Result, ensure};
use chrono::Utc;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use tokio::sync::{Semaphore, watch};
use valle_core::{
    jobs::{Job, TypedObjectRef},
    transport::{ResultEnvelope, WorkEnvelope},
    workflow::{RoutedAdmission, WorkflowCompletion, WorkflowPlan, admission_subject},
};

use crate::store::RosterStore;

pub const DEPLOYMENT_SUBJECT_ROOT: &str = "valle.deployments";
pub const MAX_LABEL: usize = 63;
pub const MAX_WORKFLOW_MESSAGE_BYTES: usize = 900_000;
const NAK_DELAY: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeadLetterRecord {
    pub reason: String,
    pub original_subject: String,
    pub deployment_id: String,
    pub runner_id: String,
    pub error: String,
    pub payload_snippet: String,
    pub received_at: chrono::DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkflowDispatch {
    pub dispatch_id: String,
    pub route_id: String,
    pub output_index: u32,
    pub subject: String,
    pub payload: DispatchPayload,
}

/// What the outbox relays. Ordinary routes carry the next job itself; a
/// route into a catalog transform service carries a request for Valled to
/// admit it, because only Valled may pin the definition revision.
#[derive(Debug, Clone, Serialize)]
#[serde(untagged)]
pub enum DispatchPayload {
    Work(WorkEnvelope),
    Admission(RoutedAdmission),
}

pub use valle_core::workflow::{
    dead_letter_subject, normalize_subject_token, source_commands_subject, workflow_consumer_name,
};

pub fn plan_result(
    result: &ResultEnvelope,
    pinned: &WorkflowPlan,
) -> Result<Vec<WorkflowDispatch>> {
    pinned.validate()?;
    let workflow = result
        .workflow
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("result has no workflow state"))?;
    workflow.validate()?;
    ensure!(
        workflow.plan == *pinned,
        "result workflow plan is not pinned here"
    );
    ensure!(
        result.system_id == pinned.world_id,
        "result belongs to another world"
    );
    let execution = result
        .execution
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("routed result has no execution context"))?;
    ensure!(
        execution.execution_id == result.execution_id && execution.trace_id == result.trace_id,
        "result execution context does not match its identity"
    );
    ensure!(
        !result.job_id.is_empty() && !result.binding_id.is_empty(),
        "result has no job or binding identity"
    );
    ensure!(
        pinned
            .routes
            .iter()
            .filter(|route| route.from_binding_id == result.binding_id)
            .all(|route| route.from_tram_id == result.tram_id),
        "result binding arrived from the wrong runner"
    );
    let mut planned = Vec::new();
    for (output_index, output) in result.outputs.iter().enumerate() {
        let output_index = u32::try_from(output_index)?;
        for route in pinned.routes.iter().filter(|route| {
            route.from_binding_id == result.binding_id
                && route.from_tram_id == result.tram_id
                && route.contract == output.contract
        }) {
            let mut next = workflow.clone();
            next.trail.push(WorkflowCompletion {
                job_id: result.job_id.clone(),
                binding_id: result.binding_id.clone(),
                output_index,
                contract: output.contract.clone(),
            });
            // The completed result remains recorded, but a branch that has
            // used its full hop budget cannot enqueue another job.
            if next.trail.len() >= pinned.max_hops as usize {
                continue;
            }
            let mut identity = blake3::Hasher::new();
            for part in [
                pinned.deployment_id.as_str(),
                result.job_id.as_str(),
                route.id.as_str(),
            ] {
                identity.update(&(part.len() as u64).to_le_bytes());
                identity.update(part.as_bytes());
            }
            identity.update(&output_index.to_le_bytes());
            let dispatch_id = format!("route-{}", identity.finalize().to_hex());
            if route.transform_id.is_some() {
                let admission = RoutedAdmission {
                    world_id: pinned.world_id.clone(),
                    route_id: route.id.clone(),
                    dispatch_id: dispatch_id.clone(),
                    execution: execution.clone(),
                    input: TypedObjectRef {
                        contract: output.contract.clone(),
                        object: output.object.clone(),
                    },
                    workflow: next,
                };
                admission.validate()?;
                planned.push(WorkflowDispatch {
                    dispatch_id,
                    route_id: route.id.clone(),
                    output_index,
                    subject: admission_subject(&pinned.deployment_id),
                    payload: DispatchPayload::Admission(admission),
                });
                continue;
            }
            let job = Job {
                schema_version: 2,
                id: dispatch_id.clone(),
                idempotency_key: dispatch_id.clone(),
                execution: execution.clone(),
                binding_id: route.to_binding_id.clone(),
                descriptor_ref: route.descriptor_ref.clone(),
                native_service: route.native_service.clone(),
                inputs: vec![TypedObjectRef {
                    contract: output.contract.clone(),
                    object: output.object.clone(),
                }],
                attempt: 0,
                workflow: Some(next),
            };
            job.validate()?;
            planned.push(WorkflowDispatch {
                dispatch_id,
                route_id: route.id.clone(),
                output_index,
                subject: route.to_subject.clone(),
                payload: DispatchPayload::Work(WorkEnvelope {
                    schema_version: 1,
                    system_id: pinned.world_id.clone(),
                    tram_id: route.to_tram_id.clone(),
                    job,
                }),
            });
        }
    }
    Ok(planned)
}

pub fn validate_workflow_result(
    result: &ResultEnvelope,
    pinned: &WorkflowPlan,
    expected_runner: &str,
) -> Result<()> {
    pinned.validate()?;
    let workflow = result
        .workflow
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("result envelope has no workflow state"))?;
    workflow.validate()?;
    ensure!(
        workflow.plan == *pinned,
        "result workflow plan does not match pinned plan"
    );
    ensure!(
        result.system_id == pinned.world_id,
        "result system_id `{}` does not match pinned world_id `{}`",
        result.system_id,
        pinned.world_id
    );
    ensure!(
        result.tram_id == expected_runner,
        "result tram_id `{}` does not match expected source runner `{expected_runner}`",
        result.tram_id
    );
    let execution = result
        .execution
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("routed result envelope has no execution context"))?;
    ensure!(
        execution.execution_id == result.execution_id && execution.trace_id == result.trace_id,
        "result execution context mismatch"
    );
    ensure!(
        !result.job_id.is_empty() && !result.binding_id.is_empty(),
        "result missing job_id or binding_id"
    );
    let has_outbound = pinned
        .routes
        .iter()
        .any(|r| r.from_binding_id == result.binding_id && r.from_tram_id == result.tram_id);
    let is_terminal = pinned
        .routes
        .iter()
        .any(|r| r.to_binding_id == result.binding_id && r.to_tram_id == result.tram_id);
    ensure!(
        has_outbound || is_terminal,
        "result runner and binding are not part of this workflow plan"
    );
    if has_outbound {
        ensure!(
            result.outputs.iter().any(|out| {
                pinned.routes.iter().any(|r| {
                    r.from_binding_id == result.binding_id
                        && r.from_tram_id == result.tram_id
                        && r.contract == out.contract
                })
            }),
            "none of the emitted outputs match an active route contract for this binding"
        );
    }
    Ok(())
}

pub async fn process_workflow_message(
    message: &async_nats::jetstream::Message,
    store: &RosterStore,
    js: &async_nats::jetstream::Context,
    pinned: &WorkflowPlan,
    runner_id: &str,
) -> Result<()> {
    if message.length > MAX_WORKFLOW_MESSAGE_BYTES {
        dead_letter(
            js,
            pinned,
            runner_id,
            &message.subject,
            "message_too_large",
            "payload exceeds 900 KiB limit",
            &message.payload,
        )
        .await?;
        message
            .ack()
            .await
            .map_err(|e| anyhow::anyhow!("ack failed: {e}"))?;
        return Ok(());
    }

    let result: ResultEnvelope = match serde_json::from_slice(&message.payload) {
        Ok(res) => res,
        Err(err) => {
            dead_letter(
                js,
                pinned,
                runner_id,
                &message.subject,
                "malformed_envelope_json",
                &err.to_string(),
                &message.payload,
            )
            .await?;
            message
                .ack()
                .await
                .map_err(|e| anyhow::anyhow!("ack failed: {e}"))?;
            return Ok(());
        }
    };

    if let Err(val_err) = validate_workflow_result(&result, pinned, runner_id) {
        dead_letter(
            js,
            pinned,
            runner_id,
            &message.subject,
            "invalid_workflow_result",
            &val_err.to_string(),
            &message.payload,
        )
        .await?;
        message
            .ack()
            .await
            .map_err(|e| anyhow::anyhow!("ack failed: {e}"))?;
        return Ok(());
    }

    match store.record_workflow_result(&result, pinned).await {
        Ok(_) => {
            message
                .ack()
                .await
                .map_err(|e| anyhow::anyhow!("ack failed: {e}"))?;
            Ok(())
        }
        Err(err) => {
            let err_str = err.to_string();
            if err_str.contains("conflicting replay") {
                dead_letter(
                    js,
                    pinned,
                    runner_id,
                    &message.subject,
                    "conflicting_replay",
                    &err_str,
                    &message.payload,
                )
                .await?;
                message
                    .ack()
                    .await
                    .map_err(|e| anyhow::anyhow!("ack failed: {e}"))?;
                Ok(())
            } else {
                tracing::warn!(%err, "transient database failure recording workflow result; message will be retried");
                let _ = message
                    .ack_with(async_nats::jetstream::AckKind::Nak(Some(NAK_DELAY)))
                    .await;
                Err(err)
            }
        }
    }
}

async fn dead_letter(
    js: &async_nats::jetstream::Context,
    pinned: &WorkflowPlan,
    runner_id: &str,
    subject: &str,
    reason: &str,
    error: &str,
    payload: &[u8],
) -> Result<()> {
    let dlq_subject = dead_letter_subject(&pinned.deployment_id, runner_id);
    let snippet = if payload.len() <= 1024 {
        String::from_utf8_lossy(payload).into_owned()
    } else {
        format!(
            "{}... (truncated)",
            String::from_utf8_lossy(&payload[..1024])
        )
    };
    let record = DeadLetterRecord {
        reason: reason.to_string(),
        original_subject: subject.to_string(),
        deployment_id: pinned.deployment_id.clone(),
        runner_id: runner_id.to_string(),
        error: error.to_string(),
        payload_snippet: snippet,
        received_at: Utc::now(),
    };
    let bytes = serde_json::to_vec(&record)?;
    let msg_id = format!("dlq-{}", blake3::hash(payload).to_hex());
    let mut headers = async_nats::HeaderMap::new();
    headers.insert("Nats-Msg-Id", msg_id.as_str());
    tracing::warn!(%reason, %error, %subject, %dlq_subject, "publishing malformed workflow result to dead-letter subject");
    js.publish_with_headers(dlq_subject, headers, bytes.into())
        .await?
        .await?;
    Ok(())
}

pub async fn verify_workflow_streams_and_consumers(
    js: &async_nats::jetstream::Context,
    plan: &WorkflowPlan,
) -> Result<Vec<String>> {
    plan.validate()?;

    for route in &plan.routes {
        // A transform route's jobs are admitted by Valled, so what must be
        // durable here is the admission subject, not the runner's queue.
        let subject = if route.transform_id.is_some() {
            admission_subject(&plan.deployment_id)
        } else {
            route.to_subject.clone()
        };
        let stream_name = js
            .stream_by_subject(&subject)
            .await
            .with_context(|| format!("target stream for subject `{subject}` not found"))?;
        let stream = js.get_stream(stream_name).await?;
        let cfg = &stream.cached_info().config;
        ensure!(
            cfg.storage == async_nats::jetstream::stream::StorageType::File,
            "workflow stream must be file-backed"
        );
        ensure!(
            cfg.retention == async_nats::jetstream::stream::RetentionPolicy::WorkQueue,
            "workflow stream must be a work queue"
        );
        ensure!(
            cfg.max_age.is_zero()
                && cfg.discard == async_nats::jetstream::stream::DiscardPolicy::New,
            "workflow stream must retain pending work without expiry or discard-old eviction"
        );
    }

    let first_subject = source_commands_subject(&plan.deployment_id, &plan.routes[0].from_tram_id);
    let commands_stream_name = js
        .stream_by_subject(&first_subject)
        .await
        .with_context(|| format!("commands stream for `{first_subject}` not found"))?;
    let commands_stream = js.get_stream(&commands_stream_name).await?;
    let cmd_cfg = &commands_stream.cached_info().config;
    ensure!(
        cmd_cfg.retention != async_nats::jetstream::stream::RetentionPolicy::Interest,
        "result stream must not use Interest retention (would drop backlogs)"
    );
    ensure!(
        cmd_cfg.discard == async_nats::jetstream::stream::DiscardPolicy::New
            || cmd_cfg.max_age.is_zero(),
        "result stream must retain unconsumed results without silent loss"
    );

    let mut workflow_runners = std::collections::BTreeSet::new();
    for route in &plan.routes {
        workflow_runners.insert(route.from_tram_id.as_str());
        workflow_runners.insert(route.to_tram_id.as_str());
    }

    let mut consumer_names = Vec::new();
    for runner in workflow_runners {
        let consumer_name = workflow_consumer_name(&plan.deployment_id, runner);
        let filter_subject = source_commands_subject(&plan.deployment_id, runner);

        let consumer_cfg = async_nats::jetstream::consumer::pull::Config {
            durable_name: Some(consumer_name.clone()),
            filter_subject,
            ack_policy: async_nats::jetstream::consumer::AckPolicy::Explicit,
            ack_wait: Duration::from_secs(60),
            max_deliver: 5,
            ..Default::default()
        };

        commands_stream
            .get_or_create_consumer(&consumer_name, consumer_cfg)
            .await
            .with_context(|| {
                format!("could not create or bind durable consumer `{consumer_name}`")
            })?;
        consumer_names.push(consumer_name);
    }

    Ok(consumer_names)
}

pub async fn run_workflow_engine(
    store: RosterStore,
    js: async_nats::jetstream::Context,
    plan: WorkflowPlan,
    batch_size: u32,
    mut shutdown: watch::Receiver<bool>,
) -> Result<()> {
    verify_workflow_streams_and_consumers(&js, &plan).await?;

    let first_subject = source_commands_subject(&plan.deployment_id, &plan.routes[0].from_tram_id);
    let commands_stream_name = js.stream_by_subject(&first_subject).await?;
    let commands_stream = js.get_stream(&commands_stream_name).await?;

    let mut workflow_runners = std::collections::BTreeSet::new();
    for route in &plan.routes {
        workflow_runners.insert(route.from_tram_id.clone());
        workflow_runners.insert(route.to_tram_id.clone());
    }

    let mut tasks = tokio::task::JoinSet::new();
    for runner in workflow_runners {
        let store = store.clone();
        let js = js.clone();
        let plan = plan.clone();
        let mut shutdown = shutdown.clone();
        let commands_stream = commands_stream.clone();
        let runner_clone = runner.clone();

        tasks.spawn(async move {
            let consumer_name = workflow_consumer_name(&plan.deployment_id, &runner_clone);
            let consumer: async_nats::jetstream::consumer::PullConsumer = commands_stream
                .get_consumer(&consumer_name).await
                .map_err(|error| anyhow::anyhow!("could not bind consumer `{consumer_name}`: {error}"))?;
            let mut messages = consumer.messages().await
                .with_context(|| format!("could not start consumer `{consumer_name}`"))?;
            let semaphore = Arc::new(Semaphore::new(16));

            loop {
                tokio::select! {
                    msg = messages.next() => {
                        let Some(msg) = msg else { anyhow::bail!("workflow consumer `{consumer_name}` ended"); };
                        match msg {
                            Ok(msg) => {
                                let permit = match semaphore.clone().acquire_owned().await {
                                    Ok(p) => p,
                                    Err(_) => break,
                                };
                                let store = store.clone();
                                let js = js.clone();
                                let plan = plan.clone();
                                let runner_id = runner_clone.clone();

                                tokio::spawn(async move {
                                    let _permit = permit;
                                    if let Err(error) = process_workflow_message(&msg, &store, &js, &plan, &runner_id).await {
                                        tracing::warn!(%error, %runner_id, "workflow result processing error");
                                    }
                                });
                            }
                            Err(error) => {
                                tracing::warn!(%error, %runner_clone, "workflow consumer stream error");
                            }
                        }
                    }
                    changed = shutdown.changed() => {
                        if changed.is_err() || *shutdown.borrow() { break; }
                    }
                }
            }
            Ok::<(), anyhow::Error>(())
        });
    }

    let relay_store = store.clone();
    let relay_js = js.clone();
    let relay_plan = plan.clone();
    let mut relay_shutdown = shutdown.clone();
    tasks.spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_millis(250));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = ticker.tick() => {
                    match relay_store.relay_workflow(&relay_plan, batch_size, &relay_js).await {
                        Ok(n) if n > 0 => {
                            tracing::info!(published = n, "relayed workflow jobs");
                        }
                        Ok(_) => {}
                        Err(error) => {
                            tracing::warn!(%error, "workflow relay tick error; will retry");
                        }
                    }
                }
                changed = relay_shutdown.changed() => {
                    if changed.is_err() || *relay_shutdown.borrow() { break; }
                }
            }
        }
        Ok::<(), anyhow::Error>(())
    });

    loop {
        tokio::select! {
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() { break; }
            }
            completed = tasks.join_next() => {
                if *shutdown.borrow() || shutdown.has_changed().is_err() { break; }
                completed.context("workflow engine has no running tasks")???;
                anyhow::bail!("workflow engine task stopped unexpectedly");
            }
        }
    }
    tasks.abort_all();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use valle_core::{
        components::{ComponentId, ComponentVersion, ContractId},
        context::ExecutionContext,
        jobs::NativeServiceTarget,
        objects::{ContentDigest, ObjectRef},
        services::OciImageReference,
        transport::PublishedOutput,
        workflow::{WorkflowPlan, WorkflowRoute, WorkflowState},
    };

    fn work(dispatch: &WorkflowDispatch) -> &WorkEnvelope {
        match &dispatch.payload {
            DispatchPayload::Work(envelope) => envelope,
            DispatchPayload::Admission(_) => panic!("expected a work dispatch"),
        }
    }

    #[test]
    fn a_transform_route_requests_admission_instead_of_dispatching() {
        let (mut plan, mut result) = fixture();
        plan.routes[1].transform_id = Some("document-mentions-usdot".into());
        result.workflow.as_mut().unwrap().plan = plan.clone();
        let dispatches = plan_result(&result, &plan).unwrap();
        assert_eq!(dispatches.len(), 2);

        // The ordinary route still carries its job directly.
        assert_eq!(dispatches[0].subject, plan.routes[0].to_subject);
        assert!(work(&dispatches[0]).job.native_service.as_ref().unwrap().transform.is_none());

        // The transform route asks Valled, never pinning a revision itself.
        let dispatch = &dispatches[1];
        assert_eq!(dispatch.subject, admission_subject(&plan.deployment_id));
        let DispatchPayload::Admission(admission) = &dispatch.payload else {
            panic!("expected an admission request");
        };
        assert_eq!(admission.dispatch_id, dispatch.dispatch_id);
        assert_eq!(admission.route_id, "index");
        assert_eq!(admission.world_id, plan.world_id);
        assert_eq!(Some(&admission.execution), result.execution.as_ref());
        assert_eq!(admission.input.object, result.outputs[0].object);
        assert_eq!(admission.workflow.trail.len(), 1);
        assert_eq!(admission.workflow.trail[0].job_id, result.job_id);
        assert!(!serde_json::to_string(admission).unwrap().contains("revision"));

        // Redelivery of the same result produces the same admission identity
        // and bytes, which the outbox and Valled both treat as one job.
        let again = plan_result(&result, &plan).unwrap();
        assert_eq!(again[1].dispatch_id, dispatch.dispatch_id);
        assert_eq!(
            serde_json::to_value(&again[1].payload).unwrap(),
            serde_json::to_value(&dispatch.payload).unwrap()
        );
        // An ordinary work dispatch still serializes as the bare envelope.
        assert_eq!(
            serde_json::to_value(&dispatches[0].payload).unwrap(),
            serde_json::to_value(work(&dispatches[0])).unwrap()
        );
    }

    fn fixture() -> (WorkflowPlan, ResultEnvelope) {
        let contract = ContractId::declared("document.text").unwrap();
        let target = NativeServiceTarget {
            service_id: ComponentId::declared("vner").unwrap(),
            version: ComponentVersion::declared("1.0.0").unwrap(),
            image: OciImageReference::pinned(
                "local/vner",
                ContentDigest::sha256("a".repeat(64)).unwrap(),
            )
            .unwrap(),
            transform: None,
        };
        let routes = ["ner", "index"].map(|id| WorkflowRoute {
            id: id.into(),
            from_binding_id: "extract".into(),
            from_tram_id: "extract".into(),
            contract: contract.clone(),
            to_binding_id: id.into(),
            to_tram_id: id.into(),
            to_subject: format!("valle.deployments.demo.runners.{id}.runs"),
            descriptor_ref: None,
            native_service: Some(target.clone()),
            transform_id: None,
        });
        let plan = WorkflowPlan {
            schema_version: 1,
            deployment_id: "deployment-1".into(),
            world_id: "investigation".into(),
            max_hops: 8,
            routes: routes.to_vec(),
        };
        let execution = ExecutionContext::public("execution-1", "trace-1");
        let result = ResultEnvelope {
            schema_version: 1,
            system_id: "investigation".into(),
            tram_id: "extract".into(),
            job_id: "source-job".into(),
            execution_id: execution.execution_id.clone(),
            trace_id: execution.trace_id.clone(),
            binding_id: "extract".into(),
            outputs: vec![PublishedOutput {
                contract,
                object: ObjectRef::immutable(
                    "minio",
                    "evidence",
                    "blobs/text.json",
                    ContentDigest::blake3("b".repeat(64)).unwrap(),
                    10,
                    "application/json",
                )
                .unwrap(),
                emitted_records: 1,
            }],
            execution: Some(execution),
            workflow: Some(WorkflowState {
                plan: plan.clone(),
                trail: vec![],
            }),
        };
        (plan, result)
    }

    #[test]
    fn fanout_keeps_refs_and_trail_and_replay_identity() {
        let (plan, result) = fixture();
        let first = plan_result(&result, &plan).unwrap();
        assert_eq!(first.len(), 2);
        assert_eq!(
            first[0].dispatch_id,
            plan_result(&result, &plan).unwrap()[0].dispatch_id
        );
        assert_ne!(first[0].dispatch_id, first[1].dispatch_id);
        for dispatch in first {
            let envelope = work(&dispatch);
            envelope
                .validate_for("investigation", &envelope.tram_id)
                .unwrap();
            assert_eq!(envelope.job.inputs[0].object, result.outputs[0].object);
            assert_eq!(envelope.job.workflow.as_ref().unwrap().trail.len(), 1);
        }
    }

    #[test]
    fn incoming_map_cannot_change_dispatch_authority() {
        let (plan, mut result) = fixture();
        result.workflow.as_mut().unwrap().plan.routes[0].to_subject = "other.runs".into();
        assert!(plan_result(&result, &plan).is_err());
    }

    #[test]
    fn matching_binding_on_wrong_runner_is_rejected() {
        let (plan, mut result) = fixture();
        result.tram_id = "another-runner".into();
        assert!(plan_result(&result, &plan).is_err());
    }

    #[test]
    fn one_hop_budget_allows_only_the_first_job() {
        let (mut plan, mut result) = fixture();
        plan.max_hops = 1;
        result.workflow.as_mut().unwrap().plan.max_hops = 1;
        assert!(plan_result(&result, &plan).unwrap().is_empty());
    }

    #[test]
    fn result_validation_enforces_runner_and_world_and_contracts() {
        let (plan, result) = fixture();
        assert!(validate_workflow_result(&result, &plan, "extract").is_ok());

        // Wrong runner
        assert!(validate_workflow_result(&result, &plan, "wrong-runner").is_err());

        // Wrong world
        let mut bad_world = result.clone();
        bad_world.system_id = "wrong-world".into();
        assert!(validate_workflow_result(&bad_world, &plan, "extract").is_err());

        // Missing workflow state
        let mut no_wf = result.clone();
        no_wf.workflow = None;
        assert!(validate_workflow_result(&no_wf, &plan, "extract").is_err());

        // Mismatched execution context
        let mut bad_exec = result.clone();
        bad_exec.execution_id = "tampered-exec".into();
        assert!(validate_workflow_result(&bad_exec, &plan, "extract").is_err());
    }

    #[test]
    fn subject_and_consumer_names_are_deterministic() {
        let dep = "01a0899b-a20a-7300-ae40-730ee4e6704b";
        let runner = "extract";
        assert_eq!(
            source_commands_subject(dep, runner),
            "valle.deployments.01a0899ba20a7300ae40730ee4e6704b.runners.extract.commands"
        );
        assert_eq!(
            workflow_consumer_name(dep, runner),
            "vroster-01a0899ba20a7300ae40730ee4e6704b-extract"
        );
        assert_eq!(
            dead_letter_subject(dep, runner),
            "valle.deployments.01a0899ba20a7300ae40730ee4e6704b.runners.extract.commands.dead"
        );
    }

    #[test]
    fn unrouted_output_contract_is_rejected() {
        let (plan, mut result) = fixture();
        result.outputs[0].contract =
            valle_core::components::ContractId::declared("other.unknown").unwrap();
        let err = validate_workflow_result(&result, &plan, "extract")
            .expect_err("unrouted contract must be rejected");
        assert!(
            err.to_string()
                .contains("none of the emitted outputs match an active route")
        );
    }

    #[test]
    fn dead_letter_record_serializes_cleanly() {
        let dlq = DeadLetterRecord {
            reason: "malformed_json".into(),
            original_subject: "valle.deployments.dep1.runners.run1.commands".into(),
            deployment_id: "dep1".into(),
            runner_id: "run1".into(),
            error: "syntax error".into(),
            payload_snippet: "bad bytes".into(),
            received_at: Utc::now(),
        };
        let bytes = serde_json::to_vec(&dlq).unwrap();
        let deserialized: DeadLetterRecord = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(deserialized.reason, "malformed_json");
        assert_eq!(deserialized.runner_id, "run1");
    }

    #[test]
    fn private_scope_tenant_isolation_is_preserved_in_planned_jobs() {
        let (plan, mut result) = fixture();
        let tenant = std::sync::Arc::new(
            valle_core::context::TenantContext::authenticated(
                valle_core::context::TenantId::authenticated("acme-corp").unwrap(),
                "cell-1",
                42,
            )
            .unwrap(),
        );
        result.execution.as_mut().unwrap().scope = valle_core::context::DataScope::Private {
            tenant: tenant.clone(),
        };
        let dispatches = plan_result(&result, &plan).unwrap();
        assert_eq!(dispatches.len(), 2);
        for dispatch in &dispatches {
            assert_eq!(
                work(dispatch).job.execution.scope,
                valle_core::context::DataScope::Private {
                    tenant: tenant.clone(),
                }
            );
        }
    }

    #[test]
    fn terminal_runner_result_is_validated_and_planned() {
        let (plan, _) = fixture();
        let execution = ExecutionContext::public("execution-terminal", "trace-terminal");
        let terminal_contract = ContractId::declared("terminal.summary").unwrap();
        let terminal_result = ResultEnvelope {
            schema_version: 1,
            system_id: "investigation".into(),
            tram_id: "ner".into(),
            job_id: "ner-job-1".into(),
            execution_id: execution.execution_id.clone(),
            trace_id: execution.trace_id.clone(),
            binding_id: "ner".into(),
            outputs: vec![PublishedOutput {
                contract: terminal_contract,
                object: ObjectRef::immutable(
                    "minio",
                    "evidence",
                    "blobs/ner.json",
                    ContentDigest::blake3("c".repeat(64)).unwrap(),
                    25,
                    "application/json",
                )
                .unwrap(),
                emitted_records: 1,
            }],
            execution: Some(execution),
            workflow: Some(WorkflowState {
                plan: plan.clone(),
                trail: vec![WorkflowCompletion {
                    job_id: "source-job".into(),
                    binding_id: "extract".into(),
                    output_index: 0,
                    contract: ContractId::declared("extracted.text").unwrap(),
                }],
            }),
        };

        // Terminal runner (has inbound route, no outbound routes) must be accepted
        assert!(validate_workflow_result(&terminal_result, &plan, "ner").is_ok());

        // Plan result for terminal runner produces no downstream dispatches
        let dispatches =
            plan_result(&terminal_result, &plan).expect("plan_result succeeds for terminal runner");
        assert!(dispatches.is_empty());

        // Non-workflow runner should be rejected
        assert!(validate_workflow_result(&terminal_result, &plan, "unknown-runner").is_err());
    }
}
