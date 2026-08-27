use uuid::Uuid;

use crate::{
    data::pgsql::{
        queries::update::{CLAIM_CONTROL_OUTBOX, CLAIM_DISPATCH_OUTBOX, MARK_CONTROL_PUBLISHED, MARK_DISPATCH_PUBLISHED, RELEASE_CONTROL_CLAIM, RELEASE_DISPATCH_CLAIM}}, 
        data::pgsql::postgres::PostgresRepository,
        proto::{
        domain::{OutboxMessage, OutboxSource},
        error::ControlPlaneError,
    }, 
};

impl OutboxSource {
    const ALL: [Self; 2] = [Self::Dispatch, Self::Control];

    const fn claim_sql(self) -> &'static str {
        match self {
            Self::Dispatch => CLAIM_DISPATCH_OUTBOX,
            Self::Control => CLAIM_CONTROL_OUTBOX,
        }
    }

    const fn published_sql(self) -> &'static str {
        match self {
            Self::Dispatch => MARK_DISPATCH_PUBLISHED,
            Self::Control => MARK_CONTROL_PUBLISHED,
        }
    }

    const fn release_sql(self) -> &'static str {
        match self {
            Self::Dispatch => RELEASE_DISPATCH_CLAIM,
            Self::Control => RELEASE_CONTROL_CLAIM,
        }
    }
}

impl PostgresRepository {
    pub async fn claim_outbox(
        &self,
        worker_id: Uuid,
        limit: i64,
    ) -> Result<Vec<OutboxMessage>, ControlPlaneError> {
        let mut messages = Vec::new();
        for source in OutboxSource::ALL {
            let remaining = limit.saturating_sub(messages.len() as i64);
            if remaining <= 0 {
                break;
            }
            messages.extend(
                sqlx::query_as(source.claim_sql())
                    .bind(worker_id)
                    .bind(remaining)
                    .fetch_all(&self.pool)
                    .await?,
            );
        }
        Ok(messages)
    }

    pub async fn mark_published(&self, message: &OutboxMessage) -> Result<(), ControlPlaneError> {
        sqlx::query(message.source.published_sql())
            .bind(message.id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn release_claim(
        &self,
        message: &OutboxMessage,
        error: &str,
    ) -> Result<(), ControlPlaneError> {
        sqlx::query(message.source.release_sql())
            .bind(message.id)
            .bind(error)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_source_selects_only_its_own_acknowledgement_queries() {
        assert_eq!(
            OutboxSource::Dispatch.published_sql(),
            MARK_DISPATCH_PUBLISHED
        );
        assert_eq!(
            OutboxSource::Control.published_sql(),
            MARK_CONTROL_PUBLISHED
        );
        assert_eq!(
            OutboxSource::Dispatch.release_sql(),
            RELEASE_DISPATCH_CLAIM
        );
        assert_eq!(
            OutboxSource::Control.release_sql(),
            RELEASE_CONTROL_CLAIM
        );
    }
}
