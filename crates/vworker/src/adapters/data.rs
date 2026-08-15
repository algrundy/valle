use std::{collections::BTreeSet, sync::Arc};

use bytes::{Bytes, BytesMut};
use futures_util::StreamExt;
use sqlx::{PgPool, postgres::PgPoolOptions};
use virgil_core::{components::HostCapability, plans::TramPlan};

/// Read-only ClickHouse transport shared by all invocations in the process.
/// Server-side `readonly=2` is set on every request; the database user should
/// also be a read-only role so the restriction is defense in depth.
pub struct ClickhouseReadClient {
    http: reqwest::Client,
    endpoint: String,
    database: String,
    credentials: Option<(String, String)>,
}

impl ClickhouseReadClient {
    pub fn new(
        endpoint: impl Into<String>,
        database: impl Into<String>,
        user: Option<String>,
        password: Option<String>,
    ) -> anyhow::Result<Self> {
        let endpoint = endpoint.into();
        let url = reqwest::Url::parse(&endpoint)?;
        anyhow::ensure!(
            matches!(url.scheme(), "https" | "http"),
            "ClickHouse endpoint must use HTTP or HTTPS"
        );
        let credentials = match (user, password) {
            (None, None) => None,
            (Some(user), Some(password)) if !user.is_empty() => Some((user, password)),
            _ => anyhow::bail!("ClickHouse user and password must be configured together"),
        };
        Ok(Self {
            http: reqwest::Client::builder()
                .connect_timeout(std::time::Duration::from_secs(5))
                .timeout(std::time::Duration::from_secs(30))
                .build()?,
            endpoint,
            database: database.into(),
            credentials,
        })
    }

    pub async fn query(&self, sql: &str, maximum_bytes: usize) -> anyhow::Result<Bytes> {
        anyhow::ensure!(
            maximum_bytes > 0,
            "ClickHouse response limit must be positive"
        );
        anyhow::ensure!(!sql.trim().is_empty(), "ClickHouse query is empty");
        let maximum_bytes_parameter = maximum_bytes.to_string();
        let mut request = self.http.post(&self.endpoint).query(&[
            ("database", self.database.as_str()),
            ("readonly", "2"),
            ("max_result_bytes", maximum_bytes_parameter.as_str()),
        ]);
        if let Some((user, password)) = &self.credentials {
            request = request.basic_auth(user, Some(password));
        }
        let response = request
            .body(sql.to_owned())
            .send()
            .await?
            .error_for_status()?;
        if let Some(length) = response.content_length() {
            anyhow::ensure!(
                length <= maximum_bytes as u64,
                "ClickHouse response is too large"
            );
        }
        let mut body = BytesMut::new();
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk?;
            anyhow::ensure!(
                body.len().saturating_add(chunk.len()) <= maximum_bytes,
                "ClickHouse response is too large"
            );
            body.extend_from_slice(&chunk);
        }
        Ok(body.freeze())
    }
}

/// A process-long PostgreSQL pool whose sessions default to read-only.
/// Production credentials should independently carry only SELECT grants.
pub struct PostgresReadClient {
    pool: PgPool,
}

impl PostgresReadClient {
    pub async fn connect(url: &str, maximum_connections: u32) -> anyhow::Result<Self> {
        anyhow::ensure!(
            maximum_connections > 0,
            "Postgres pool size must be positive"
        );
        let pool = PgPoolOptions::new()
            .max_connections(maximum_connections)
            .acquire_timeout(std::time::Duration::from_secs(5))
            .after_connect(|connection, _| {
                Box::pin(async move {
                    sqlx::query("SET default_transaction_read_only = on")
                        .execute(connection)
                        .await?;
                    Ok(())
                })
            })
            .connect(url)
            .await?;
        Ok(Self { pool })
    }

    pub(super) fn pool(&self) -> &PgPool {
        &self.pool
    }
}

/// Optional infrastructure clients selected by the pinned tram's grants.
/// A worker with no database capability creates no database connections.
#[derive(Default)]
pub struct DataClients {
    clickhouse: Option<Arc<ClickhouseReadClient>>,
    postgres: Option<Arc<PostgresReadClient>>,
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

fn required(name: &str) -> anyhow::Result<String> {
    let value = std::env::var(name).map_err(|_| anyhow::anyhow!("{name} is required"))?;
    anyhow::ensure!(!value.trim().is_empty(), "{name} cannot be empty");
    Ok(value)
}

fn optional(name: &str, default: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| default.to_owned())
}
