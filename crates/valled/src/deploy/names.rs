use uuid::Uuid;

const DEPLOYMENT_SUBJECT_ROOT: &str = "valle.deployments";

/// Returns the deployment-scoped NATS prefix shared by one runner's subjects.
pub fn runner_subject_prefix(deployment_id: Uuid, runner_id: &str) -> String {
    let deployment = deployment_id.simple();
    let runner = runner_token(runner_id, MAX_LABEL);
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
    let runner = runner_token(runner_id, MAX_LABEL);
    format!("vworker-{deployment}-{runner}")
}

/// Returns the dead-letter subject paired with a runner's input subject.
pub fn runner_dead_letter_subject(deployment_id: Uuid, runner_id: &str) -> String {
    format!("{}.dead", runner_input_subject(deployment_id, runner_id))
}

/// Longest permitted DNS label, and therefore the longest permitted
/// Kubernetes object name.
const MAX_LABEL: usize = 63;

/// Returns the Kubernetes workload name for one runner of one deployment
/// revision.
///
/// Deployment-scoped, like the NATS subjects and consumers above: an active
/// revision and a staged candidate of the same world share runner ids and may
/// both exist at once, so the world id alone is not a safe uniqueness key.
/// The name is a valid DNS label, stays within 63 characters, keeps a
/// readable runner fragment when one fits, and falls back to a deterministic
/// hash suffix so two long runner ids sharing a prefix cannot collide.
pub fn runner_workload_name(deployment_id: Uuid, runner_id: &str) -> String {
    revision_scoped_name(deployment_id, runner_id, "")
}

/// Returns the ConfigMap name carrying one runner's native-service
/// configuration. Revision-scoped for the same reason, so a new revision can
/// never mutate the active revision's immutable service configuration.
pub fn runner_config_map_name(deployment_id: Uuid, runner_id: &str) -> String {
    revision_scoped_name(deployment_id, runner_id, "-config")
}

fn revision_scoped_name(deployment_id: Uuid, runner_id: &str, suffix: &str) -> String {
    // Fixed width: `valle-` plus 32 hexadecimal characters.
    let prefix = format!("valle-{}", deployment_id.simple());
    let available = MAX_LABEL - prefix.len() - 1 - suffix.len();
    let fragment = runner_token(runner_id, available);
    format!("{prefix}-{fragment}{suffix}")
}

/// Produces a readable but identity-preserving token for a runner.
///
/// Plain lowercase DNS labels stay unchanged. Any normalization or
/// truncation appends a digest of the original bytes, so distinct legal
/// Valle identifiers such as `foo.bar`, `foo_bar`, and `foo-bar` cannot
/// collapse onto one Kubernetes object or JetStream consumer.
fn runner_token(value: &str, maximum: usize) -> String {
    let normalized = normalize(value);
    if normalized == value && normalized.len() <= maximum {
        return normalized;
    }

    let hash = blake3::hash(value.as_bytes()).to_hex()[..8].to_owned();
    let head_capacity = maximum.saturating_sub(hash.len() + 1);
    let head = normalized
        .chars()
        .take(head_capacity)
        .collect::<String>()
        .trim_end_matches('-')
        .to_owned();
    if head.is_empty() {
        hash
    } else {
        format!("{head}-{hash}")
    }
}

/// Produces a DNS-label-safe Kubernetes resource name.

pub fn resource_name(value: &str) -> String {
    normalize(value)
        .chars()
        .take(MAX_LABEL)
        .collect::<String>()
        .trim_end_matches('-')
        .into()
}

fn normalize(value: &str) -> String {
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
    normalized.to_owned()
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
    fn workload_names_are_revision_scoped_and_dns_safe() {
        let first = deployment_id();
        let second = Uuid::parse_str("01a0899b-a20a-7300-ae40-730ee4e6704c").unwrap();

        assert_eq!(
            runner_workload_name(first, "documents"),
            format!("valle-{}-documents", first.simple())
        );
        assert_eq!(
            runner_config_map_name(first, "documents"),
            format!("valle-{}-documents-config", first.simple())
        );
        // Active and candidate revisions of one world share runner ids and
        // must still land on different Kubernetes objects.
        assert_ne!(
            runner_workload_name(first, "documents"),
            runner_workload_name(second, "documents")
        );
        let normalized = runner_workload_name(first, "SEC.Documents");
        assert!(normalized.starts_with(&format!("valle-{}-sec-documents-", first.simple())));
        assert!(normalized.len() <= MAX_LABEL);
    }

    #[test]
    fn long_runner_names_are_truncated_without_colliding() {
        let id = deployment_id();
        let long = "a-very-long-runner-identifier-that-cannot-possibly-fit";
        let sibling = format!("{long}-sibling");

        for name in [
            runner_workload_name(id, long),
            runner_workload_name(id, &sibling),
            runner_config_map_name(id, long),
            runner_config_map_name(id, &sibling),
        ] {
            assert!(name.len() <= 63, "`{name}` exceeds a DNS label");
            assert!(
                name.starts_with(|c: char| c.is_ascii_alphanumeric())
                    && name.ends_with(|c: char| c.is_ascii_alphanumeric()),
                "`{name}` is not a valid DNS label"
            );
            assert!(
                name.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'),
                "`{name}` contains characters a DNS label cannot carry"
            );
        }

        assert_ne!(
            runner_workload_name(id, long),
            runner_workload_name(id, &sibling)
        );
        assert_eq!(
            runner_workload_name(id, long),
            runner_workload_name(id, long),
            "truncated names must stay deterministic"
        );
    }

    #[test]
    fn runner_ids_are_normalized_for_routing() {
        let normalized = runner_input_subject(deployment_id(), "SEC.Documents");
        assert!(normalized.contains(".runners.sec-documents-"));
        assert!(normalized.ends_with(".runs"));
    }

    #[test]
    fn normalization_cannot_merge_distinct_runner_identities() {
        let id = deployment_id();
        let dotted = runner_input_subject(id, "foo.bar");
        let underscored = runner_input_subject(id, "foo_bar");
        let dashed = runner_input_subject(id, "foo-bar");

        assert_ne!(dotted, underscored);
        assert_ne!(dotted, dashed);
        assert_ne!(underscored, dashed);
        assert_ne!(
            runner_workload_name(id, "foo.bar"),
            runner_workload_name(id, "foo-bar")
        );
    }
}
