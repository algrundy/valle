use std::{collections::HashMap, sync::Arc};

use crate::{fixtures, proto::ViewEnvelope};

#[derive(Clone)]
pub struct AppState {
    pub(crate) views: Arc<HashMap<i32, ViewEnvelope>>,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            views: Arc::new(fixtures::all()),
        }
    }
}
