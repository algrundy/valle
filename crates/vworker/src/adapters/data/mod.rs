mod aux;
pub mod chread;
pub mod pgread;

use std::{collections::BTreeSet, sync::Arc};

use valle_core::{components::HostCapability, plans::TramPlan};

use crate::adapters::data::{
    aux::{optional, required},
    chread::ClickhouseReadClient,
    pgread::PostgresReadClient,
};

#[derive(Default)]
pub struct DataClients {
    pub clickhouse: Option<Arc<ClickhouseReadClient>>,
    pub postgres: Option<Arc<PostgresReadClient>>,
}

impl DataClients {
    pub async fn from_environment(plan: &TramPlan) -> anyhow::Result<Self> {
        let clickhouse_granted = plan.bindings.iter().any(|binding| {
            binding
                .capabilities
                .contains(&HostCapability::ReadClickhouse)
        });
        let postgres_granted = plan
            .bindings
            .iter()
            .any(|binding| binding.capabilities.contains(&HostCapability::ReadPostgres));

        let clickhouse = if clickhouse_granted {
            Some(Arc::new(ClickhouseReadClient::new(
                required("VWORKER_CLICKHOUSE_URL")?,
                optional("VWORKER_CLICKHOUSE_DATABASE", "default"),
                std::env::var("VWORKER_CLICKHOUSE_USER").ok(),
                std::env::var("VWORKER_CLICKHOUSE_PASSWORD").ok(),
            )?))
        } else {
            None
        };
        let postgres = if postgres_granted {
            let maximum_connections = optional("VWORKER_POSTGRES_POOL_SIZE", "4").parse()?;
            Some(Arc::new(
                PostgresReadClient::connect(
                    &required("VWORKER_POSTGRES_URL")?,
                    maximum_connections,
                )
                .await?,
            ))
        } else {
            None
        };
        Ok(Self {
            clickhouse,
            postgres,
        })
    }

    pub fn clickhouse(
        &self,
        capabilities: &BTreeSet<HostCapability>,
    ) -> anyhow::Result<&Arc<ClickhouseReadClient>> {
        anyhow::ensure!(
            capabilities.contains(&HostCapability::ReadClickhouse),
            "component was not granted ClickHouse access"
        );
        self.clickhouse
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("ClickHouse client is not configured"))
    }

    pub fn postgres(
        &self,
        capabilities: &BTreeSet<HostCapability>,
    ) -> anyhow::Result<&Arc<PostgresReadClient>> {
        anyhow::ensure!(
            capabilities.contains(&HostCapability::ReadPostgres),
            "component was not granted Postgres access"
        );
        self.postgres
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Postgres client is not configured"))
    }
}
