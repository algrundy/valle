use std::{fs, path::Path};

use anyhow::Context;
use clickhouse::Client;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClickHouseWriteConfig {
    #[serde(default = "default_url")]
    pub url: String,

    #[serde(default = "default_database")]
    pub database: String,

    #[serde(default = "default_user")]
    pub user: String,

    #[serde(default)]
    pub password: String,

    #[serde(default = "default_batch_size")]
    pub batch_size: usize,
}

impl Default for ClickHouseWriteConfig {
    fn default() -> Self {
        Self {
            url: default_url(),
            database: default_database(),
            user: default_user(),
            password: String::new(),
            batch_size: default_batch_size(),
        }
    }
}

impl ClickHouseWriteConfig {
    pub fn from_toml_file(path: impl AsRef<Path>) -> anyhow::Result<Self> {
        let path = path.as_ref();
        let raw = fs::read_to_string(path)
            .with_context(|| format!("failed to read ClickHouse writer config: {}", path.display()))?;

        let mut config: Self = toml::from_str(&raw)
            .with_context(|| format!("failed to parse ClickHouse writer config: {}", path.display()))?;

        if config.batch_size == 0 {
            config.batch_size = default_batch_size();
        }

        Ok(config)
    }

    pub fn client(&self) -> Client {
        Client::default()
            .with_url(&self.url)
            .with_database(&self.database)
            .with_user(&self.user)
            .with_password(&self.password)
    }
}

fn default_url() -> String {
    "http://localhost:8123".to_string()
}

fn default_database() -> String {
    "gumpla".to_string()
}

fn default_user() -> String {
    "default".to_string()
}

fn default_batch_size() -> usize {
    10_000
}
