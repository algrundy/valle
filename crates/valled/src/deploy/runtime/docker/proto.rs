use async_nats::jetstream::stream::RetentionPolicy;

pub const LABEL_MANAGED_BY: &str = "valle.dev/managed-by";
pub const LABEL_DEPLOYMENT: &str = "valle.dev/deployment-id";
pub const LABEL_WORLD: &str = "valle.dev/world-id";
pub const LABEL_RUNNER: &str = "valle.dev/runner-id";
pub const LABEL_REPLICA: &str = "valle.dev/replica";
pub const LABEL_PLAN_DIGEST: &str = "valle.dev/plan-digest";
pub const MANAGED_BY: &str = "valled";

pub const RUNS_STREAM: &str = "VALLE_RUNS";
pub const COMMANDS_STREAM: &str = "VALLE_COMMANDS";
pub const DEAD_LETTER_STREAM: &str = "VALLE_RUN_DLQ";
pub const AUDIT_STREAM: &str = "VALLE_AUDIT_V3";

pub(crate) struct DockerOutput {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

#[derive(Clone)]
pub(crate) struct StreamSpec {
    pub name: &'static str,
    pub subjects: &'static [&'static str],
    pub retention: RetentionPolicy,
}

pub(crate) const STREAMS: &[StreamSpec] = &[
    StreamSpec {
        name: RUNS_STREAM,
        subjects: &["valle.deployments.*.runners.*.runs"],
        retention: RetentionPolicy::WorkQueue,
    },
    StreamSpec {
        name: COMMANDS_STREAM,
        subjects: &["valle.deployments.*.runners.*.commands"],
        retention: RetentionPolicy::Limits,
    },
    StreamSpec {
        name: DEAD_LETTER_STREAM,
        subjects: &["valle.deployments.*.runners.*.runs.dead"],
        retention: RetentionPolicy::Limits,
    },
    StreamSpec {
        name: AUDIT_STREAM,
        subjects: &["valle.audit.>"],
        retention: RetentionPolicy::Limits,
    },
];
