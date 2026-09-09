//! Detects silent worker death without repeatedly scanning the database.
//!
//! A dead process cannot publish `Stopped` or `Failed`, so heartbeat
//! ingestion alone is not enough: something must notice the *absence* of a
//! heartbeat. This maintains an in-memory deadline per runtime instance,
//! refreshed on `Started`/`Ready`/`Heartbeat` and cleared on
//! `Stopped`/`Failed`. When a deadline expires, it asks the repository to
//! mark that instance stale — but only if the database row is still exactly
//! what it was when the deadline was scheduled, so a heartbeat that arrived
//! concurrently with expiry (or a newer deadline that already superseded
//! this one) can never be clobbered by a stale timer.
//!
//! This first implementation assumes a single active runtime-status deadline
//! owner (one `valled` process). If `valled` is later horizontally
//! replicated, this needs leader election or must move to a dedicated
//! runtime observer so two processes cannot race to expire the same
//! instance.

use std::{
    cmp::Reverse,
    collections::{BinaryHeap, HashMap},
    sync::Arc,
    time::Duration,
};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use tokio::{
    sync::{Mutex, Notify},
    time::Instant,
};
use uuid::Uuid;

use crate::{data::pgsql::postgres::PostgresRepository, proto::error::ControlPlaneError};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct InstanceKey {
    pub deployment_id: Uuid,
    pub runner_id: String,
    pub instance_id: String,
}

/// What a deadline expiration acts on. Kept as a trait so the timer logic in
/// [`DeadlineMonitor`] can be unit-tested without a live database.
#[async_trait]
pub trait ExpiryHandler: Send + Sync {
    /// Marks one instance stale, but only if `sequence`/`last_seen_at` still
    /// match what is currently recorded. Returns whether it actually marked
    /// anything stale.
    async fn expire_if_current(
        &self,
        key: &InstanceKey,
        sequence: i64,
        last_seen_at: DateTime<Utc>,
    ) -> Result<bool, ControlPlaneError>;

    /// One-time startup hydration: every currently active observation and
    /// its fingerprint, used to rebuild deadlines without a repeating scan.
    async fn active_observations(
        &self,
    ) -> Result<Vec<(InstanceKey, i64, DateTime<Utc>)>, ControlPlaneError>;
}

#[async_trait]
impl ExpiryHandler for PostgresRepository {
    async fn expire_if_current(
        &self,
        key: &InstanceKey,
        sequence: i64,
        last_seen_at: DateTime<Utc>,
    ) -> Result<bool, ControlPlaneError> {
        self.mark_observation_stale_if_current(
            key.deployment_id,
            &key.runner_id,
            &key.instance_id,
            sequence,
            last_seen_at,
        )
        .await
    }

    async fn active_observations(
        &self,
    ) -> Result<Vec<(InstanceKey, i64, DateTime<Utc>)>, ControlPlaneError> {
        let observations = self.active_runtime_observations().await?;
        Ok(observations
            .into_iter()
            .map(|observation| {
                (
                    InstanceKey {
                        deployment_id: observation.deployment_id,
                        runner_id: observation.worker_id,
                        instance_id: observation.instance_id,
                    },
                    observation.last_sequence,
                    observation.last_seen_at,
                )
            })
            .collect())
    }
}

#[derive(Debug, Clone, Copy)]
struct Snapshot {
    sequence: i64,
    last_seen_at: DateTime<Utc>,
}

struct Scheduled {
    key: InstanceKey,
    snapshot: Snapshot,
}

struct Inner {
    /// Current (deadline, generation) per instance. An expiring timer is
    /// only honored if its captured generation still matches this map: a
    /// refresh bumps the generation and pushes a new heap entry, which is
    /// exactly what lets a newer heartbeat silently invalidate an older,
    /// still in-flight timer.
    current: HashMap<InstanceKey, (Instant, u64)>,
    heap: BinaryHeap<Reverse<(Instant, u64)>>,
    scheduled: HashMap<u64, Scheduled>,
    next_generation: u64,
}

impl Inner {
    fn new() -> Self {
        Self {
            current: HashMap::new(),
            heap: BinaryHeap::new(),
            scheduled: HashMap::new(),
            next_generation: 1,
        }
    }
}

pub struct DeadlineMonitor {
    timeout: Duration,
    inner: Mutex<Inner>,
    notify: Notify,
    handler: Arc<dyn ExpiryHandler>,
}

impl DeadlineMonitor {
    pub fn new(handler: Arc<dyn ExpiryHandler>, timeout: Duration) -> Arc<Self> {
        Arc::new(Self {
            timeout,
            inner: Mutex::new(Inner::new()),
            notify: Notify::new(),
            handler,
        })
    }

    /// Refreshes (or creates) the deadline for one instance. Called on
    /// `Started`, `Ready`, and `Heartbeat`.
    pub async fn refresh(&self, key: InstanceKey, sequence: i64, last_seen_at: DateTime<Utc>) {
        self.schedule(key, sequence, last_seen_at, Instant::now() + self.timeout)
            .await;
    }

    async fn schedule(
        &self,
        key: InstanceKey,
        sequence: i64,
        last_seen_at: DateTime<Utc>,
        deadline: Instant,
    ) {
        let mut inner = self.inner.lock().await;
        let generation = inner.next_generation;
        inner.next_generation += 1;
        inner.current.insert(key.clone(), (deadline, generation));
        inner.scheduled.insert(
            generation,
            Scheduled {
                key,
                snapshot: Snapshot {
                    sequence,
                    last_seen_at,
                },
            },
        );
        inner.heap.push(Reverse((deadline, generation)));
        drop(inner);
        self.notify.notify_one();
    }

    /// Removes the deadline for one instance. Called on `Stopped` and
    /// `Failed`: those are terminal signals the instance sent about itself,
    /// so there is nothing left to detect the silent death of.
    pub async fn remove(&self, key: &InstanceKey) {
        let mut inner = self.inner.lock().await;
        inner.current.remove(key);
    }

    /// One-time startup hydration: rebuilds deadlines for every active
    /// observation from a single database query, instead of a repeating
    /// scan.
    pub async fn hydrate(&self) -> Result<(), ControlPlaneError> {
        for (key, sequence, last_seen_at) in self.handler.active_observations().await? {
            let age = Utc::now().signed_duration_since(last_seen_at);
            let remaining = self
                .timeout
                .saturating_sub(Duration::from_secs(age.num_seconds().max(0) as u64));
            let deadline = Instant::now() + remaining;
            self.schedule(key, sequence, last_seen_at, deadline).await;
        }
        Ok(())
    }

    /// Runs the expiration loop until `shutdown` reports true. Every
    /// expiration that still matches the current generation calls the
    /// [`ExpiryHandler`], which is itself a no-op if the row has moved on
    /// since this deadline was scheduled.
    pub async fn run(&self, mut shutdown: tokio::sync::watch::Receiver<bool>) {
        loop {
            let next = {
                let inner = self.inner.lock().await;
                inner.heap.peek().map(|Reverse((deadline, _))| *deadline)
            };
            match next {
                None => {
                    tokio::select! {
                        _ = self.notify.notified() => {}
                        changed = shutdown.changed() => {
                            if changed.is_err() || *shutdown.borrow() { return; }
                        }
                    }
                }
                Some(deadline) => {
                    tokio::select! {
                        _ = tokio::time::sleep_until(deadline) => {
                            self.fire_due().await;
                        }
                        _ = self.notify.notified() => {}
                        changed = shutdown.changed() => {
                            if changed.is_err() || *shutdown.borrow() { return; }
                        }
                    }
                }
            }
        }
    }

    async fn fire_due(&self) {
        let due = {
            let mut inner = self.inner.lock().await;
            let mut due = Vec::new();
            while let Some(Reverse((deadline, generation))) = inner.heap.peek().copied() {
                if deadline > Instant::now() {
                    break;
                }
                inner.heap.pop();
                due.push(generation);
            }
            due
        };
        for generation in due {
            self.fire_one(generation).await;
        }
    }

    async fn fire_one(&self, generation: u64) {
        let fireable = {
            let mut inner = self.inner.lock().await;
            let Some(scheduled) = inner.scheduled.remove(&generation) else {
                return;
            };
            let still_current = inner
                .current
                .get(&scheduled.key)
                .is_some_and(|(_, current_generation)| *current_generation == generation);
            still_current.then_some(scheduled)
        };
        let Some(scheduled) = fireable else {
            // A newer heartbeat superseded this timer before it fired.
            return;
        };
        match self
            .handler
            .expire_if_current(
                &scheduled.key,
                scheduled.snapshot.sequence,
                scheduled.snapshot.last_seen_at,
            )
            .await
        {
            Ok(true) => {
                tracing::warn!(
                    deployment_id = %scheduled.key.deployment_id,
                    runner_id = %scheduled.key.runner_id,
                    instance_id = %scheduled.key.instance_id,
                    "runtime instance heartbeat deadline expired; marked stale"
                );
                let mut inner = self.inner.lock().await;
                inner.current.remove(&scheduled.key);
            }
            Ok(false) => {
                // The row had already moved on; nothing to do.
            }
            Err(error) => {
                tracing::error!(
                    deployment_id = %scheduled.key.deployment_id,
                    runner_id = %scheduled.key.runner_id,
                    instance_id = %scheduled.key.instance_id,
                    %error,
                    "could not mark expired runtime instance stale; will not retry until the next heartbeat cycle"
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex as StdMutex;
    use tokio::sync::watch;

    #[derive(Default)]
    struct FakeHandler {
        expired: StdMutex<Vec<InstanceKey>>,
        fail_next: std::sync::atomic::AtomicBool,
    }

    #[async_trait]
    impl ExpiryHandler for FakeHandler {
        async fn expire_if_current(
            &self,
            key: &InstanceKey,
            _sequence: i64,
            _last_seen_at: DateTime<Utc>,
        ) -> Result<bool, ControlPlaneError> {
            if self
                .fail_next
                .swap(false, std::sync::atomic::Ordering::SeqCst)
            {
                return Err(ControlPlaneError::Invalid("boom".into()));
            }
            self.expired.lock().unwrap().push(key.clone());
            Ok(true)
        }

        async fn active_observations(
            &self,
        ) -> Result<Vec<(InstanceKey, i64, DateTime<Utc>)>, ControlPlaneError> {
            Ok(Vec::new())
        }
    }

    fn key(id: &str) -> InstanceKey {
        InstanceKey {
            deployment_id: Uuid::nil(),
            runner_id: "extract".into(),
            instance_id: id.into(),
        }
    }

    async fn run_briefly(monitor: Arc<DeadlineMonitor>, for_at_least: Duration) {
        let (tx, rx) = watch::channel(false);
        let handle = tokio::spawn({
            let monitor = Arc::clone(&monitor);
            async move { monitor.run(rx).await }
        });
        tokio::time::sleep(for_at_least).await;
        tx.send(true).ok();
        handle.await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn silent_instance_expires_after_timeout() {
        let handler = Arc::new(FakeHandler::default());
        let monitor = DeadlineMonitor::new(handler.clone(), Duration::from_millis(50));
        monitor.refresh(key("a"), 1, Utc::now()).await;

        run_briefly(monitor, Duration::from_millis(200)).await;

        assert_eq!(handler.expired.lock().unwrap().as_slice(), &[key("a")]);
    }

    #[tokio::test(start_paused = true)]
    async fn heartbeat_refresh_postpones_expiration() {
        let handler = Arc::new(FakeHandler::default());
        let monitor = DeadlineMonitor::new(handler.clone(), Duration::from_millis(50));
        monitor.refresh(key("a"), 1, Utc::now()).await;

        tokio::time::sleep(Duration::from_millis(30)).await;
        // Refreshed before the original deadline: the old timer must not
        // fire at its original time.
        monitor.refresh(key("a"), 2, Utc::now()).await;

        run_briefly(Arc::clone(&monitor), Duration::from_millis(40)).await;
        assert!(
            handler.expired.lock().unwrap().is_empty(),
            "refreshed deadline must not have expired yet"
        );

        run_briefly(monitor, Duration::from_millis(60)).await;
        assert_eq!(handler.expired.lock().unwrap().as_slice(), &[key("a")]);
    }

    #[tokio::test(start_paused = true)]
    async fn an_old_timer_cannot_expire_after_a_newer_heartbeat() {
        let handler = Arc::new(FakeHandler::default());
        let monitor = DeadlineMonitor::new(handler.clone(), Duration::from_millis(50));
        monitor.refresh(key("a"), 1, Utc::now()).await;
        // Bump the generation without changing the wall-clock deadline much;
        // the old generation's heap entry is still scheduled to fire first
        // in relative terms, so this specifically exercises the
        // generation-mismatch guard rather than only the deadline itself.
        monitor.refresh(key("a"), 2, Utc::now()).await;

        run_briefly(monitor, Duration::from_millis(80)).await;
        // Only one expiration for the key, from the current generation.
        assert_eq!(handler.expired.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn remove_clears_the_deadline_so_it_never_fires() {
        let handler = Arc::new(FakeHandler::default());
        let monitor = DeadlineMonitor::new(handler.clone(), Duration::from_millis(30));
        monitor.refresh(key("a"), 1, Utc::now()).await;
        monitor.remove(&key("a")).await;

        run_briefly(monitor, Duration::from_millis(100)).await;
        assert!(handler.expired.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn run_stops_cleanly_on_shutdown_signal() {
        let handler = Arc::new(FakeHandler::default());
        let monitor = DeadlineMonitor::new(handler, Duration::from_secs(60));
        let (tx, rx) = watch::channel(false);
        let handle = tokio::spawn(async move { monitor.run(rx).await });
        tx.send(true).ok();
        tokio::time::timeout(Duration::from_secs(1), handle)
            .await
            .expect("consumer did not shut down promptly")
            .unwrap();
    }
}
