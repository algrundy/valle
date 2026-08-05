#[derive(Debug, Clone)]
pub struct NeoConfig {
    pub uri: String,
    pub user: String,
    pub password: String,
}

impl NeoConfig {
    pub fn local_dev() -> Self {
        Self {
            uri: "bolt://localhost:7687".to_string(),
            user: "neo4j".to_string(),
            password: "password".to_string(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ExportConfig {
    pub provider: String,
    pub dataset: String,
    pub path: String,

    pub batch_size: Option<usize>,
    pub limit: Option<usize>,
    pub wipe: Option<bool>,

    pub sink: String,
    pub out_dir: Option<String>,

    pub delimiter: Option<u8>,
    pub headers: bool,
}
