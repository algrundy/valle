use uuid::Uuid;

use crate::{
    data::pgsql::{
        postgres::PostgresRepository,
        queries::insert::{INSERT_DISPATCH, INSERT_JOB},
    },
    proto::{domain::DispatchJob, error::ControlPlaneError},
};

impl PostgresRepository {
    pub async fn enqueue_job(&self, job: &DispatchJob) -> Result<(), ControlPlaneError> {
        let envelope = &job.envelope;
        envelope
            .validate_for(&envelope.system_id, &envelope.tram_id)
            .map_err(|error| ControlPlaneError::Invalid(error.to_string()))?;
        let mut transaction = self.pool.begin().await?;
        sqlx::query(INSERT_JOB)
            .bind(job.dispatch_id)
            .bind(Uuid::parse_str(&envelope.job.execution.execution_id).unwrap_or(job.dispatch_id))
            .bind(&envelope.system_id)
            .bind(sqlx::types::Json(&envelope.job.execution.scope))
            .bind(sqlx::types::Json(&envelope.job))
            .execute(&mut *transaction)
            .await?;
        sqlx::query(INSERT_DISPATCH)
            .bind(job.dispatch_id)
            .bind(job.dispatch_id)
            .bind(&job.subject)
            .bind(sqlx::types::Json(envelope))
            .execute(&mut *transaction)
            .await?;
        transaction.commit().await?;
        Ok(())
    }
}
