//! Concurrency, rate, cooldown and memory bounds shared by all jobs.
use crate::config::{Loaded, RateLimit};
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// Longest a job will wait on a rate limiter while holding its slots. Longer
/// waits are handed back to JetStream as a delayed redelivery instead.
pub const MAX_LOCAL_RATE_WAIT: Duration = Duration::from_secs(5);
const MEMORY_UNIT: usize = 1024;

struct TokenBucket {
    capacity: f64,
    tokens: f64,
    per_second: f64,
    updated: Instant,
}

impl TokenBucket {
    fn new(rate: RateLimit) -> Self {
        Self {
            capacity: f64::from(rate.burst),
            tokens: f64::from(rate.burst),
            per_second: rate.requests_per_second,
            updated: Instant::now(),
        }
    }

    /// Reserves one token and returns how long to wait before using it.
    fn reserve(&mut self, now: Instant) -> Duration {
        let elapsed = now.saturating_duration_since(self.updated).as_secs_f64();
        self.tokens = (self.tokens + elapsed * self.per_second).min(self.capacity);
        self.updated = now;
        self.tokens -= 1.0;
        if self.tokens >= 0.0 {
            Duration::ZERO
        } else {
            Duration::from_secs_f64(-self.tokens / self.per_second)
        }
    }

    fn refund(&mut self) {
        self.tokens = (self.tokens + 1.0).min(self.capacity);
    }
}

pub struct TargetLimiter {
    concurrency: Arc<Semaphore>,
    bucket: Mutex<TokenBucket>,
    cooldown_until: Mutex<Option<Instant>>,
}

pub enum RateDecision {
    /// Proceed after sleeping this long (bounded by [`MAX_LOCAL_RATE_WAIT`]).
    Wait(Duration),
    /// Too far out; release slots and redeliver after this delay.
    Defer(Duration),
}

impl TargetLimiter {
    pub fn cooldown_remaining(&self) -> Option<Duration> {
        let until = (*self.cooldown_until.lock().unwrap())?;
        until.checked_duration_since(Instant::now())
    }

    /// Provider asked us to back off (429/503 `Retry-After`): every job for
    /// this target is deferred until then, not only the one that saw it.
    pub fn cool_down(&self, delay: Duration) {
        let until = Instant::now() + delay;
        let mut current = self.cooldown_until.lock().unwrap();
        if current.is_none_or(|c| c < until) {
            *current = Some(until);
        }
    }

    pub async fn acquire(&self) -> OwnedSemaphorePermit {
        self.concurrency
            .clone()
            .acquire_owned()
            .await
            .expect("target semaphore is never closed")
    }

    pub fn reserve_rate(&self) -> RateDecision {
        let mut bucket = self.bucket.lock().unwrap();
        let wait = bucket.reserve(Instant::now());
        if wait <= MAX_LOCAL_RATE_WAIT {
            RateDecision::Wait(wait)
        } else {
            bucket.refund();
            RateDecision::Defer(wait)
        }
    }
}

#[derive(Default)]
pub struct Counters {
    pub jobs_started: AtomicU64,
    pub captures_staged: AtomicU64,
    pub captures_reused: AtomicU64,
    pub terminal_failures: AtomicU64,
    pub retries: AtomicU64,
    pub bytes_staged: AtomicU64,
    pub in_flight: AtomicU64,
}

impl Counters {
    pub fn add(counter: &AtomicU64, value: u64) {
        counter.fetch_add(value, Ordering::Relaxed);
    }
}

pub struct Limits {
    pub global: Arc<Semaphore>,
    memory: Arc<Semaphore>,
    memory_budget: usize,
    pub targets: BTreeMap<String, TargetLimiter>,
    pub counters: Counters,
}

impl Limits {
    pub fn new(loaded: &Loaded) -> Self {
        let limits = &loaded.config.limits;
        let targets = loaded
            .config
            .targets
            .iter()
            .map(|(alias, target)| {
                (
                    alias.clone(),
                    TargetLimiter {
                        concurrency: Arc::new(Semaphore::new(target.max_concurrency)),
                        bucket: Mutex::new(TokenBucket::new(target.rate_limit)),
                        cooldown_until: Mutex::new(None),
                    },
                )
            })
            .collect();
        Self {
            global: Arc::new(Semaphore::new(limits.max_in_flight)),
            memory: Arc::new(Semaphore::new(limits.memory_budget_bytes / MEMORY_UNIT)),
            memory_budget: limits.memory_budget_bytes,
            targets,
            counters: Counters::default(),
        }
    }

    /// Reserves response-buffer memory for one capture. Held until the capture
    /// is staged or abandoned, so total buffered bytes stay within budget.
    pub async fn reserve_memory(&self, bytes: usize) -> OwnedSemaphorePermit {
        let units = bytes
            .div_ceil(MEMORY_UNIT)
            .min(self.memory_budget / MEMORY_UNIT)
            .max(1);
        self.memory
            .clone()
            .acquire_many_owned(units as u32)
            .await
            .expect("memory semaphore is never closed")
    }

    pub fn memory_available(&self) -> usize {
        self.memory.available_permits() * MEMORY_UNIT
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_bucket_spaces_requests() {
        let mut bucket = TokenBucket::new(RateLimit {
            requests_per_second: 2.0,
            burst: 2,
        });
        let now = Instant::now();
        bucket.updated = now;
        assert_eq!(bucket.reserve(now), Duration::ZERO);
        assert_eq!(bucket.reserve(now), Duration::ZERO);
        let third = bucket.reserve(now);
        assert!(third > Duration::from_millis(450) && third <= Duration::from_millis(500));
        let later = now + Duration::from_secs(10);
        assert_eq!(bucket.reserve(later), Duration::ZERO, "refills up to burst");
    }
}
