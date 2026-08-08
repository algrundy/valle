use std::sync::Arc;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TenantId(String);

impl TenantId {
    pub fn from_authenticated_claim(value: impl Into<String>) -> anyhow::Result<Self> {
        let value = value.into();
        anyhow::ensure!(!value.trim().is_empty(), "authenticated tenant id is empty");
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Identity and routing claims shared across Virgil. Storage credentials and
/// database names deliberately do not live here; each service resolves its own
/// least-privilege capability from this context.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TenantContext {
    tenant_id: TenantId,
    cell_id: String,
    authorization_revision: u64,
}

impl TenantContext {
    pub fn from_authenticated_route(
        tenant_id: TenantId,
        cell_id: impl Into<String>,
        authorization_revision: u64,
    ) -> anyhow::Result<Self> {
        let cell_id = cell_id.into();
        anyhow::ensure!(!cell_id.trim().is_empty(), "cell id is empty");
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

impl DataScope {
    pub fn private_tenant(&self) -> Option<&TenantContext> {
        match self {
            Self::Public => None,
            Self::Private { tenant } => Some(tenant),
        }
    }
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
