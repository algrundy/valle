use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentDraft {
    pub id: String,
    pub version: String,
    pub abi: String,
    pub accepts: Vec<String>,
    pub emits: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubsystemDraft {
    pub id: String,
    pub version: String,
    pub scope: String,
    pub document_types: Vec<String>,
    pub components: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Deployment {
    pub ordinal: u64,
    pub subsystem_id: String,
    pub source_digest: String,
    pub manifest_digest: String,
    pub source: String,
    pub deployment_id: Option<String>,
    pub status: String,
}

impl ComponentDraft {
    pub fn declaration(&self) -> String {
        format!(
            "component {} {{\n    implements: {}\n    version: {}\n    abi: {}\n    accepts: [{}]\n    emits: [{}]\n}}\n",
            self.id,
            self.abi,
            self.version,
            self.abi,
            self.accepts.join(", "),
            self.emits.join(", ")
        )
    }
}

impl SubsystemDraft {
    pub fn source(&self, components: &[ComponentDraft]) -> anyhow::Result<String> {
        anyhow::ensure!(!self.components.is_empty(), "select at least one component");
        let selected = self
            .components
            .iter()
            .map(|id| {
                components
                    .iter()
                    .find(|candidate| &candidate.id == id)
                    .ok_or_else(|| anyhow::anyhow!("component `{id}` is not drafted"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut source = selected
            .iter()
            .map(|component| component.declaration())
            .collect::<Vec<_>>()
            .join("\n");
        let bindings = selected
            .iter()
            .map(|component| format!("{}@{}", component.id, component.version))
            .collect::<Vec<_>>()
            .join(", ");
        source.push_str(&format!(
            r#"
subsystem {} {{
    version: {}
    document_types: [{}]
    external_inputs: [document.raw]
    external_outputs: [fact.candidate]
    lanes: [process]
    scope: {}
}}

lane process {{
    subsystem: {}
    class: target
    engine: vact
    components: [{}]
    accepts: [document.raw]
    emits: [fact.candidate]
    minimum_replicas: 1
    maximum_replicas: 4
    concurrency: 2
    ordering: unordered
    audit_subject: virgil.audit.{}.process
    audit_failure: required
}}
"#,
            self.id,
            self.version,
            self.document_types.join(", "),
            self.scope,
            self.id,
            bindings,
            self.id
        ));
        Ok(source)
    }
}

pub fn list(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .collect()
}
