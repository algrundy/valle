use anyhow::Result;
use std::{env, path::PathBuf};

#[derive(Debug, Clone)]
pub struct EngineConfig {
    pub ner_model_dir: PathBuf,
    pub ner_max_length: usize,
    pub ner_score_threshold: f32,

    pub clickhouse_url: Option<String>,
    pub clickhouse_database: String,

    pub api_addr: String,
}

impl EngineConfig {
    pub fn from_env() -> Result<Self> {
        Ok(Self {
            ner_model_dir: env_or("GUMPLA_NER_MODEL_DIR", "./models/bert-base-NER-onnx").into(),
            ner_max_length: env_or("GUMPLA_NER_MAX_LENGTH", "512").parse()?,
            ner_score_threshold: env_or("GUMPLA_NER_SCORE_THRESHOLD", "0.80").parse()?,

            clickhouse_url: env::var("CLICKHOUSE_URL").ok(),
            clickhouse_database: env_or("CLICKHOUSE_DATABASE", "gumpla"),

            api_addr: env_or("GUMPLA_API_ADDR", "127.0.0.1:7890"),
        })
    }
}

fn env_or(key: &str, fallback: &str) -> String {
    env::var(key).unwrap_or_else(|_| fallback.to_string())
}
