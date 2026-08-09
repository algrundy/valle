use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::objects::validate_token;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct TenantId(String);

impl TenantId {
    pub fn authenticated(value: impl Into<String>) -> anyhow::Result<Self> {
        let value = value.into();
        validate_token("tenant id", &value)?;
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for TenantId {
    type Error = String;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::authenticated(value).map_err(|error| error.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TenantContext {
    tenant_id: TenantId,
    cell_id: String,
    authorization_revision: u64,
}

impl TenantContext {
    pub fn authenticated(
        tenant_id: TenantId,
        cell_id: impl Into<String>,
        authorization_revision: u64,
    ) -> anyhow::Result<Self> {
        let cell_id = cell_id.into();
        validate_token("cell id", &cell_id)?;
        anyhow::ensure!(
            authorization_revision > 0,
            "authorization revision must be positive"
        );
        Ok(Self {
            tenant_id,
            cell_id,
            authorization_revision,
        })
    }

    pub fn tenant_id(&self) -> &TenantId {
        &self.tenant_id
    }

    pub fn cell_id(&self) -> &str {
        &self.cell_id
    }

    pub fn authorization_revision(&self) -> u64 {
        self.authorization_revision
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "visibility", rename_all = "snake_case")]
pub enum DataScope {
    Public,
    Private { tenant: Arc<TenantContext> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionContext {
    pub execution_id: String,
    pub trace_id: String,
    pub scope: DataScope,
    pub deadline_unix_ms: Option<u64>,
}

impl ExecutionContext {
    pub fn public(execution_id: impl Into<String>, trace_id: impl Into<String>) -> Self {
        Self {
            execution_id: execution_id.into(),
            trace_id: trace_id.into(),
            scope: DataScope::Public,
            deadline_unix_ms: None,
        }
    }

    pub fn private(
        execution_id: impl Into<String>,
        trace_id: impl Into<String>,
        tenant: Arc<TenantContext>,
    ) -> Self {
        Self {
            execution_id: execution_id.into(),
            trace_id: trace_id.into(),
            scope: DataScope::Private { tenant },
            deadline_unix_ms: None,
        }
    }
}
