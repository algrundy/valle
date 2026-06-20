use std::{env, net::SocketAddr, path::PathBuf, sync::Arc};

use anyhow::{Context, Result};
use tantivy::{Index, IndexWriter};
use tokio::sync::Mutex;

use crate::schema::{build_schema, ClerkSchema};

/// Clerk is the long-running search daemon.
///
/// gumpla-tweak should call Clerk over HTTP to update these indexes.
/// gumpla-ctl should call Clerk over HTTP to search them.
#[derive(Debug, Clone)]
pub struct ClerkConfig {
    pub bind_addr: SocketAddr,
    /// Default is ./gumpla-index in the parent/runtime crate directory.
    /// Override with GUMPLA_INDEX_DIR when needed.
    pub index_root: PathBuf,
    pub heap_size_bytes: usize,
    pub clickhouse_url: Option<String>,
    pub clickhouse_database: Option<String>,
    pub clickhouse_user: Option<String>,
    pub clickhouse_password: Option<String>,
}

impl ClerkConfig {
    pub fn from_env() -> Result<Self> {
        let bind_addr = env::var("GUMPLA_CLERK_BIND")
            .unwrap_or_else(|_| "127.0.0.1:7788".to_string())
            .parse()
            .context("invalid GUMPLA_CLERK_BIND")?;

        let index_root = env::var("GUMPLA_INDEX_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("gumpla-index"));

        let heap_size_bytes = env::var("GUMPLA_CLERK_HEAP_BYTES")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(50_000_000);

        Ok(Self {
            bind_addr,
            index_root,
            heap_size_bytes,
            clickhouse_url: env::var("GUMPLA_CLICKHOUSE_URL").ok(),
            clickhouse_database: env::var("GUMPLA_CLICKHOUSE_DATABASE").ok(),
            clickhouse_user: env::var("GUMPLA_CLICKHOUSE_USER").ok(),
            clickhouse_password: env::var("GUMPLA_CLICKHOUSE_PASSWORD").ok(),
        })
    }
}

pub const INDEX_DOCS: &str = "docs";
pub const INDEX_ENTITIES: &str = "entities";
pub const INDEX_FACTS: &str = "facts";

#[derive(Clone)]
pub struct MultiIndex {
    pub config: ClerkConfig,
    pub schema: ClerkSchema,
    pub docs: Arc<ManagedIndex>,
    pub entities: Arc<ManagedIndex>,
    pub facts: Arc<ManagedIndex>,
}

impl MultiIndex {
    pub fn open(config: ClerkConfig) -> Result<Self> {
        std::fs::create_dir_all(&config.index_root)?;
        let schema = build_schema();

        Ok(Self {
            docs: Arc::new(ManagedIndex::open(
                config.index_root.join(INDEX_DOCS),
                schema.clone(),
                config.heap_size_bytes,
            )?),
            entities: Arc::new(ManagedIndex::open(
                config.index_root.join(INDEX_ENTITIES),
                schema.clone(),
                config.heap_size_bytes,
            )?),
            facts: Arc::new(ManagedIndex::open(
                config.index_root.join(INDEX_FACTS),
                schema.clone(),
                config.heap_size_bytes,
            )?),
            config,
            schema,
        })
    }

    pub fn named(&self, name: &str) -> Option<Arc<ManagedIndex>> {
        match name {
            INDEX_DOCS => Some(self.docs.clone()),
            INDEX_ENTITIES => Some(self.entities.clone()),
            INDEX_FACTS => Some(self.facts.clone()),
            _ => None,
        }
    }

    pub fn names() -> [&'static str; 3] {
        [INDEX_DOCS, INDEX_ENTITIES, INDEX_FACTS]
    }
}

pub struct ManagedIndex {
    pub index: Index,
    pub writer: Mutex<IndexWriter>,
}

impl ManagedIndex {
    fn open(path: PathBuf, schema: ClerkSchema, heap_size_bytes: usize) -> Result<Self> {
        std::fs::create_dir_all(&path)?;

        let index = match Index::open_in_dir(&path) {
            Ok(index) => index,
            Err(_) => Index::create_in_dir(&path, schema.schema.clone())?,
        };

        let writer = index.writer(heap_size_bytes)?;

        Ok(Self {
            index,
            writer: Mutex::new(writer),
        })
    }
}
