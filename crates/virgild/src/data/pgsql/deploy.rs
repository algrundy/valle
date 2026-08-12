#[derive(Clone, Copy)]
pub enum DeploymentWorkerStatus {
    Planned,
    Retained,
}

impl DeploymentWorkerStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Planned => "planned",
            Self::Retained => "retained",
        }
    }
}

pub struct DeploymentWorkerRow<'a> {
    pub id: &'a str,
    pub kind: &'a str,
    pub minimum_replicas: i32,
    pub maximum_replicas: i32,
    pub input_subject: Option<&'a str>,
    pub output_subject: Option<&'a str>,
    pub plan_bucket: Option<&'a str>,
    pub plan_key: Option<&'a str>,
    pub plan_digest: Option<&'a str>,
    pub status: DeploymentWorkerStatus,
}
