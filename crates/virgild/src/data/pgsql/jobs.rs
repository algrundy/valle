use uuid::Uuid;

use crate::{
    data::pgsql::{postgres::PostgresRepository, sql},
    proto::{domain::DispatchJob, error::ControlPlaneError},
};

impl PostgresRepository {
    pub async fn enqueue_job(&self, job: &DispatchJob) -> Result<(), ControlPlaneError> {
        let mut transaction = self.pool.begin().await?;
        sqlx::query(sql::INSERT_JOB)
            .bind(job.dispatch_id)
            .bind(Uuid::parse_str(&job.resolved.execution.execution_id).unwrap_or(job.dispatch_id))
            .bind(&job.subsystem)
            .bind(sqlx::types::Json(&job.resolved.execution.scope))
            .bind(sqlx::types::Json(&job.resolved))
            .execute(&mut *transaction)
            .await?;
        sqlx::query(sql::INSERT_DISPATCH)
            .bind(job.dispatch_id)
            .bind(job.dispatch_id)
            .bind(format!("virgil.jobs.{}", job.subsystem))
            .bind(sqlx::types::Json(&job.resolved))
            .execute(&mut *transaction)
            .await?;
        transaction.commit().await?;
        Ok(())
    }
}
