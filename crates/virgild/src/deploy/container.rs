use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContainerSpec {
    pub image: String,
    pub args: Vec<String>,
}

impl ContainerSpec {
    /// Generic runtime template configured per component by its immutable plan.
    pub fn vworker(image: impl Into<String>) -> Self {
        Self {
            image: image.into(),
            args: vec!["run".into()],
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RetainedRole {
    pub id: String,
    pub kind: String,
    pub minimum_replicas: u32,
    pub maximum_replicas: u32,
}
