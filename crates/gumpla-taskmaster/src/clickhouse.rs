use anyhow::Result;
use tracing::info;

/// Thin ClickHouse seam.
///
/// This intentionally starts as an orchestration boundary, not a full ORM/client.
/// The next pass can replace `execute` with HTTP/native ClickHouse inserts while
/// keeping handlers focused on *what* analytical job should run.
#[derive(Debug, Clone)]
pub struct ClickHouse {
    url: Option<String>,
    database: String,
}

impl ClickHouse {
    pub fn new(url: Option<String>, database: String) -> Self {
        Self { url, database }
    }

    pub async fn record_task_started(&self, task_id: &str, kind: &str) -> Result<()> {
        self.execute(&format!(
            "/* task_started task_id={} kind={} database={} */",
            task_id, kind, self.database
        ))
        .await
    }

    pub async fn record_task_completed(&self, task_id: &str) -> Result<()> {
        self.execute(&format!("/* task_completed task_id={} */", task_id))
            .await
    }

    pub async fn record_task_failed(&self, task_id: &str, error: &str) -> Result<()> {
        self.execute(&format!(
            "/* task_failed task_id={} error={} */",
            task_id,
            sanitize_comment(error)
        ))
        .await
    }

    pub async fn execute(&self, sql: &str) -> Result<()> {
        match &self.url {
            Some(url) => {
                // Placeholder on purpose: wire reqwest/clickhouse crate here next.
                info!(%url, %sql, "clickhouse execute placeholder");
            }
            None => {
                info!(%sql, "clickhouse disabled; dry-run execute");
            }
        }
        Ok(())
    }
}

fn sanitize_comment(value: &str) -> String {
    value.replace("*/", "* /").replace('\n', " ")
}
