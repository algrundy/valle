use std::time::Duration;

use sqlx::postgres::PgListener;
use tokio::sync::{mpsc, watch};

use crate::daemon::consts::SUBMISSION_CHANNEL;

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
