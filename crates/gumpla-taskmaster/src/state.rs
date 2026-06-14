use crate::clickhouse::ClickHouse;
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct TaskmasterState {
    pub clickhouse: ClickHouse,
    pub source_config_dir: PathBuf,
}
