//! Durable fetch deduplication plus the original per-chain feedback policy.
//!
//! `fetch` keys span runs; `DedupeKey` below deliberately remains chain-scoped.
//! PostgreSQL claims and outbox writes are atomic. Delivery is at least once.

pub mod fetch;
pub mod nats;
pub mod page;
pub mod page_nats;
pub mod page_store;
pub mod postgres;

use anyhow::{Result, ensure};
use valle_core::objects::ContentDigest;

/// Identity of one target input state within one causal chain.
///
/// `input_state_digest` must be computed from the canonical, complete input
/// state for the target binding (including input ports/contracts), not from a
/// single output object or the NATS message ID. The deployment/plan fields
/// prevent collisions between independently deployed graph revisions.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DedupeKey {
    deployment_id: String,
    plan_digest: ContentDigest,
    chain_id: String,
    target_binding_id: String,
    input_state_digest: ContentDigest,
}

impl DedupeKey {
    pub fn new(
        deployment_id: impl Into<String>,
        plan_digest: ContentDigest,
        chain_id: impl Into<String>,
        target_binding_id: impl Into<String>,
        input_state_digest: ContentDigest,
    ) -> Result<Self> {
        let deployment_id = deployment_id.into();
        let chain_id = chain_id.into();
        let target_binding_id = target_binding_id.into();
        validate_token("deployment id", &deployment_id)?;
        validate_token("chain id", &chain_id)?;
        validate_token("target binding id", &target_binding_id)?;
        Ok(Self {
            deployment_id,
            plan_digest,
            chain_id,
            target_binding_id,
            input_state_digest,
        })
    }

    pub fn deployment_id(&self) -> &str {
        &self.deployment_id
    }

    pub fn plan_digest(&self) -> &ContentDigest {
        &self.plan_digest
    }

    pub fn chain_id(&self) -> &str {
        &self.chain_id
    }

    pub fn target_binding_id(&self) -> &str {
        &self.target_binding_id
    }

    pub fn input_state_digest(&self) -> &ContentDigest {
        &self.input_state_digest
    }
}

/// A hard circuit breaker for a single causal chain, not a lifetime limit on
/// a long-running pipeline. An independent root event starts at hop zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FeedbackPolicy {
    max_hops: u32,
}

impl FeedbackPolicy {
    pub fn new(max_hops: u32) -> Result<Self> {
        ensure!(max_hops > 0, "feedback max_hops must be positive");
        Ok(Self { max_hops })
    }

    pub fn max_hops(self) -> u32 {
        self.max_hops
    }

    /// Returns the hop assigned to a newly enqueued feedback job, or stops
    /// before it is enqueued if this chain has reached its configured limit.
    pub fn next_hop(self, parent_hop: u32) -> FeedbackDecision {
        if parent_hop >= self.max_hops {
            FeedbackDecision::StopAtHopLimit
        } else {
            FeedbackDecision::Enqueue {
                hop: parent_hop + 1,
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeedbackDecision {
    Enqueue { hop: u32 },
    StopAtHopLimit,
}

fn validate_token(label: &str, value: &str) -> Result<()> {
    ensure!(!value.is_empty(), "{label} is empty");
    ensure!(
        value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-' | b':')),
        "{label} contains an unsupported character"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn digest(hex_digit: char) -> ContentDigest {
        ContentDigest::blake3(hex_digit.to_string().repeat(64)).unwrap()
    }

    #[test]
    fn hop_limit_is_per_chain_not_wall_clock() {
        let policy = FeedbackPolicy::new(3).unwrap();
        assert_eq!(policy.next_hop(0), FeedbackDecision::Enqueue { hop: 1 });
        assert_eq!(policy.next_hop(2), FeedbackDecision::Enqueue { hop: 3 });
        assert_eq!(policy.next_hop(3), FeedbackDecision::StopAtHopLimit);
        assert_eq!(policy.next_hop(10), FeedbackDecision::StopAtHopLimit);
    }

    #[test]
    fn rejects_disabled_or_invalid_policy() {
        assert!(FeedbackPolicy::new(0).is_err());
        assert_eq!(
            FeedbackPolicy::new(u32::MAX)
                .unwrap()
                .next_hop(u32::MAX - 1),
            FeedbackDecision::Enqueue { hop: u32::MAX }
        );
    }

    #[test]
    fn identity_is_scoped_to_chain_target_and_plan() {
        let make = |chain: &str, target: &str, plan: char| {
            DedupeKey::new("deployment-1", digest(plan), chain, target, digest('b')).unwrap()
        };
        let key = make("root-1", "target-a", 'a');
        assert_eq!(key, make("root-1", "target-a", 'a'));
        assert_ne!(key, make("root-2", "target-a", 'a'));
        assert_ne!(key, make("root-1", "target-b", 'a'));
        assert_ne!(key, make("root-1", "target-a", 'c'));
        assert_ne!(
            key,
            DedupeKey::new(
                "deployment-2",
                digest('a'),
                "root-1",
                "target-a",
                digest('b')
            )
            .unwrap()
        );
        assert_ne!(
            key,
            DedupeKey::new(
                "deployment-1",
                digest('a'),
                "root-1",
                "target-a",
                digest('c')
            )
            .unwrap()
        );
        assert!(DedupeKey::new("bad id", digest('a'), "root-1", "target-a", digest('b')).is_err());
    }
}
