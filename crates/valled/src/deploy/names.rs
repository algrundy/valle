use uuid::Uuid;

const DEPLOYMENT_SUBJECT_ROOT: &str = "valle.deployments";

/// Returns the deployment-scoped NATS prefix shared by one runner's subjects.
pub fn runner_subject_prefix(deployment_id: Uuid, runner_id: &str) -> String {
    let deployment = deployment_id.simple();
    let runner = resource_name(runner_id);
    format!("{DEPLOYMENT_SUBJECT_ROOT}.{deployment}.runners.{runner}")
}

/// Returns the subject from which a runner receives units of work.
pub fn runner_input_subject(deployment_id: Uuid, runner_id: &str) -> String {
    format!("{}.runs", runner_subject_prefix(deployment_id, runner_id))
}

/// Returns the subject on which a runner publishes successful results.
pub fn runner_output_subject(deployment_id: Uuid, runner_id: &str) -> String {
    format!(
        "{}.commands",
        runner_subject_prefix(deployment_id, runner_id)
    )
}

/// Returns the durable JetStream consumer owned by one deployment runner.
pub fn runner_consumer_name(deployment_id: Uuid, runner_id: &str) -> String {
    let deployment = deployment_id.simple();
    let runner = resource_name(runner_id);
    format!("vworker-{deployment}-{runner}")
}

/// Returns the dead-letter subject paired with a runner's input subject.
pub fn runner_dead_letter_subject(deployment_id: Uuid, runner_id: &str) -> String {
    format!("{}.dead", runner_input_subject(deployment_id, runner_id))
}

/// Produces a DNS-label-safe Kubernetes resource name.

pub fn resource_name(value: &str) -> String {
    let normalized = value
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() {
                character.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>();
    let normalized = normalized.trim_matches('-');
    let normalized = if normalized.is_empty() {
        "valle"
    } else {
        normalized
    };
    normalized
        .chars()
        .take(63)
        .collect::<String>()
        .trim_end_matches('-')
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn deployment_id() -> Uuid {
        Uuid::parse_str("01a0899b-a20a-7300-ae40-730ee4e6704b").unwrap()
    }

    #[test]
    fn runner_names_share_one_deployment_scoped_prefix() {
        let id = deployment_id();
        let prefix = "valle.deployments.01a0899ba20a7300ae40730ee4e6704b.runners.documents";

        assert_eq!(runner_subject_prefix(id, "documents"), prefix);
        assert_eq!(
            runner_input_subject(id, "documents"),
            format!("{prefix}.runs")
        );
        assert_eq!(
            runner_output_subject(id, "documents"),
            format!("{prefix}.commands")
        );
        assert_eq!(
            runner_dead_letter_subject(id, "documents"),
            format!("{prefix}.runs.dead")
        );
        assert_eq!(
            runner_consumer_name(id, "documents"),
            "vworker-01a0899ba20a7300ae40730ee4e6704b-documents"
        );
    }

    #[test]
    fn runner_names_change_with_the_deployment() {
        let first = deployment_id();
        let second = Uuid::parse_str("01a0899b-a20a-7300-ae40-730ee4e6704c").unwrap();

        assert_ne!(
            runner_input_subject(first, "documents"),
            runner_input_subject(second, "documents")
        );
        assert_ne!(
            runner_consumer_name(first, "documents"),
            runner_consumer_name(second, "documents")
        );
    }

    #[test]
    fn runner_ids_are_normalized_for_routing() {
        assert!(
            runner_input_subject(deployment_id(), "SEC.Documents")
                .ends_with(".runners.sec-documents.runs")
        );
    }
}
