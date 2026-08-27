use uuid::Uuid;

use crate::{
    data::pgsql::{
        postgres::PostgresRepository,
        queries::update::{CLAIM_SUBMISSIONS, COMPLETE_SUBMISSION, REJECT_SUBMISSION},
    },
    proto::{domain::ValangSubmission, error::ControlPlaneError},
};

impl PostgresRepository {
    pub async fn claim_submissions(
        &self,
        worker_id: Uuid,
        limit: i64,
    ) -> Result<Vec<ValangSubmission>, ControlPlaneError> {
        Ok(sqlx::query_as(CLAIM_SUBMISSIONS)
            .bind(worker_id)
            .bind(limit)
            .fetch_all(&self.pool)
            .await?)
    }

    pub async fn complete_submission(
        &self,
        id: Uuid,
        digest: &str,
    ) -> Result<(), ControlPlaneError> {
        sqlx::query(COMPLETE_SUBMISSION)
            .bind(id)
            .bind(digest)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn reject_submission(
        &self,
        id: Uuid,
        diagnostic: &str,
    ) -> Result<(), ControlPlaneError> {
        sqlx::query(REJECT_SUBMISSION)
            .bind(id)
            .bind(serde_json::json!({"message": diagnostic}))
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}
