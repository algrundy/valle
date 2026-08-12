use serde::{Deserialize, Serialize};

use crate::deploy::aux::safe_name;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContainerSpec {
    pub name: String,
    pub image: String,
    pub command: Vec<String>,
    pub dockerfile: String,

    pub worker_plan_keys: Vec<String>,
}

impl ContainerSpec {
    pub fn dummy(subsystem_id: &str, image: &str, worker_plan_keys: Vec<String>) -> Self {
        Self {
            name: safe_name(&format!("virgil-{subsystem_id}")),
            image: image.to_owned(),
            command: vec!["sh".into(), "-c".into(), "printf 'hello world\\n'".into()],
            dockerfile: "FROM alpine:3.20\nCMD [\"sh\", \"-c\", \"printf 'hello world\\\\n'\"]\n"
                .into(),
            worker_plan_keys,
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
