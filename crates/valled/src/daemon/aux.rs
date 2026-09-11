use std::{sync::Arc, time::Duration};

use sqlx::postgres::PgListener;
use tokio::sync::{mpsc, watch};

use crate::{
    daemon::consts::SUBMISSION_CHANNEL, data::pgsql::postgres::PostgresRepository,
    deploy::runtime::RuntimeActuator,
};

pub async fn notification_loop(
    database_url: String,
    wake: mpsc::Sender<()>,
    mut shutdown: watch::Receiver<bool>,
) -> anyhow::Result<()> {
    loop {
        let connection = PgListener::connect(&database_url).await;
        match connection {
            Ok(mut listener) => {
                listener.listen(SUBMISSION_CHANNEL).await?;
                loop {
                    tokio::select! {
                        notification = listener.recv() => match notification {
                            Ok(_) => { wake.try_send(()).ok(); }
                            Err(error) => {
                                tracing::warn!(%error, "Postgres notification listener disconnected; reconnecting");
                                break;
                            }
                        },
                        changed = shutdown.changed() => {
                            if changed.is_err() || *shutdown.borrow() { return Ok(()); }
                        }
                    }
                }
            }
            Err(error) => {
                tracing::warn!(%error, "could not connect Postgres notification listener; retrying")
            }
        }
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(1)) => {},
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() { return Ok(()); }
            }
        }
    }
}

pub async fn polling_loop(
    poll_interval: Duration,
    wake: mpsc::Sender<()>,
    mut shutdown: watch::Receiver<bool>,
) -> anyhow::Result<()> {
    let mut poll = tokio::time::interval(poll_interval);
    poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            _ = poll.tick() => { wake.try_send(()).ok(); }
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() { return Ok(()); }
            }
        }
    }
}

/// Continuously converges runtime state without blocking submission handling.
///
/// Draining and reconciliation share one sequential loop so cleanup of an old
/// revision cannot race a reconciliation pass repairing that same revision.
/// Tokio's first interval tick is immediate, providing startup recovery, and
/// subsequent ticks never overlap even if an actuator pass runs long.
pub async fn runtime_control_loop(
    repository: PostgresRepository,
    actuator: Arc<dyn RuntimeActuator>,
    interval: Duration,
    mut shutdown: watch::Receiver<bool>,
) {
    let mut tick = tokio::time::interval(interval);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        tokio::select! {
            _ = tick.tick() => {
                if let Err(error) = repository.drain_deployments(actuator.as_ref()).await {
                    tracing::error!(%error, "could not advance draining deployments");
                }
                if let Err(error) = repository
                    .reconcile_runtime(actuator.as_ref(), None, None)
                    .await
                {
                    tracing::error!(%error, "automatic runtime reconciliation failed");
                }
            }
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    return;
                }
            }
        }
    }
}
