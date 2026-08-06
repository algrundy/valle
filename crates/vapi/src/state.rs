use std::{collections::HashMap, sync::Arc};

use tokio::sync::RwLock;

use crate::{fixtures, proto::ViewEnvelope};

#[derive(Clone)]
pub struct AppState {
    pub(crate) views: Arc<HashMap<i32, ViewEnvelope>>,
    pub(crate) uploads: Arc<RwLock<HashMap<String, PendingUpload>>>,
}

#[derive(Clone, Debug)]
pub(crate) struct PendingUpload {
    pub filename: String,
    pub byte_length: u64,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            views: Arc::new(fixtures::all()),
            uploads: Arc::new(RwLock::new(HashMap::new())),
        }
    }
}
