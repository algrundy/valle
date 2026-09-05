use sqlx::Row;
use valle_core::releases::ComponentRelease;

use crate::{
    data::pgsql::{
        postgres::PostgresRepository,
        queries::{
            insert::REGISTER_RELEASE,
            select::{RELEASE_EXISTS, RESOLVE_RELEASE},
            update::{ACTIVATE_RELEASE, DEACTIVATE_RELEASES},
        },
    },
    proto::error::ControlPlaneError,
};

impl PostgresRepository {
    pub async fn register_release(
        &self,
        release: &ComponentRelease,
    ) -> Result<(), ControlPlaneError> {
        let result = sqlx::query(REGISTER_RELEASE)
            .bind(&release.component_id)
            .bind(&release.version)
            .bind(release.descriptor.abi.as_str())
            .bind(sqlx::types::Json(release))
            .execute(&self.pool)
            .await?;
        if result.rows_affected() == 0 {
            return Err(ControlPlaneError::Invalid(format!(
                "release {}@{} is immutable and already has different content",
                release.component_id, release.version
            )));
        }
        Ok(())
    }

    pub async fn activate_release(
        &self,
        component_id: &str,
        version: &str,
    ) -> Result<(), ControlPlaneError> {
        let mut transaction = self.pool.begin().await?;
        let exists = sqlx::query_scalar::<_, bool>(RELEASE_EXISTS)
            .bind(component_id)
            .bind(version)
            .fetch_one(&mut *transaction)
            .await?;
        if !exists {
            return Err(ControlPlaneError::ReleaseNotFound {
                component_id: component_id.into(),
                version: version.into(),
            });
        }
        sqlx::query(DEACTIVATE_RELEASES)
            .bind(component_id)
            .execute(&mut *transaction)
            .await?;
        sqlx::query(ACTIVATE_RELEASE)
            .bind(component_id)
            .bind(version)
            .execute(&mut *transaction)
            .await?;
        transaction.commit().await?;
        Ok(())
    }

    pub async fn resolve_release(
        &self,
        component_id: &str,
        version: Option<&str>,
    ) -> Result<ComponentRelease, ControlPlaneError> {
        let row = sqlx::query(RESOLVE_RELEASE)
            .bind(component_id)
            .bind(version)
            .fetch_optional(&self.pool)
            .await?;
        let row = row.ok_or_else(|| match version {
            Some(version) => ControlPlaneError::ReleaseNotFound {
                component_id: component_id.into(),
                version: version.into(),
            },
            None => ControlPlaneError::NoActiveRelease(component_id.into()),
        })?;
        Ok(row
            .try_get::<sqlx::types::Json<ComponentRelease>, _>("release")?
            .0)
    }
}
