//! Pack registration and blueprint templates.
//!
//! A pack names the capabilities it brings and the blueprints it offers; it
//! never copies their catalog metadata or configuration schemas. Those stay
//! with the release that owns them (`ComponentCatalog` on a signed Wasm release
//! or a native-service descriptor). The application assembly decides which
//! packs are loaded; this crate only defines and checks their shape.
//!
//! A [`BlueprintTemplate`] is how a high-level mode produces an ordinary saved
//! composition: the template carries complete default settings, and each mode
//! parameter overwrites exactly one JSON Pointer inside one symbol's settings.
//! Applying a template to an existing revision touches only the pointers whose
//! parameters were supplied, so settings edited elsewhere survive.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{
    components::{ComponentId, ComponentVersion},
    config_schema::ConfigurationSchema,
    objects::validate_token,
};

pub const PACK_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackManifest {
    pub schema_version: u32,
    pub pack_id: String,
    pub version: String,
    pub display_name: String,
    pub description: String,
    /// Resident services this pack contributes to the builder catalog,
    /// resolved against the deployment's configured descriptors.
    #[serde(default)]
    pub native_services: Vec<ServiceRequirement>,
    #[serde(default)]
    pub templates: Vec<BlueprintTemplate>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceRequirement {
    pub service_id: ComponentId,
    pub version: ComponentVersion,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModeId {
    Intelligence,
    Mission,
}

/// World visibility a template's composition is lowered with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TemplateScope {
    Public,
    Tenant,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlueprintTemplate {
    pub template_id: String,
    pub mode: ModeId,
    pub display_name: String,
    pub description: String,
    pub scope: TemplateScope,
    /// Draft 2020-12 schema for the mode form's parameters.
    pub parameters_schema: Value,
    pub symbols: Vec<TemplateSymbol>,
    #[serde(default)]
    pub links: Vec<TemplateLink>,
    pub parameters: Vec<TemplateParameter>,
    /// Present when the blueprint runs bounded missions once deployed.
    #[serde(default)]
    pub mission: Option<MissionProfile>,
}

/// How a deployed blueprint runs a bounded mission, stated as data so the
/// platform needs no knowledge of the domain. The acquisition service
/// itself remains the authority on what a request may ask for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MissionProfile {
    /// The template symbol whose resident service performs the acquisition.
    pub symbol_id: String,
    /// Pointer in that service's settings to its object of named bindings.
    pub bindings_pointer: String,
    /// Contract of the request document a mission job carries.
    pub request_contract: crate::components::ContractId,
    /// Draft 2020-12 schema the request document must satisfy before a
    /// mission is accepted.
    pub request_schema: Value,
    /// Pointers inside the selected binding whose values, joined with `:`,
    /// name the physical resource the mission holds exclusively.
    pub resource_key: Vec<String>,
    /// Pointer inside the binding to the object scope
    /// (`{connection_id, store_id, bucket, prefix}`) requests are written to.
    pub input_scope: String,
    /// Upper bound on a mission's deadline.
    pub maximum_deadline_seconds: u32,
}

impl MissionProfile {
    pub fn validate(&self, symbols: &BTreeSet<&str>) -> anyhow::Result<()> {
        anyhow::ensure!(
            symbols.contains(self.symbol_id.as_str()),
            "mission profile names unknown symbol `{}`",
            self.symbol_id
        );
        ConfigurationSchema::compile(&self.request_schema)?;
        anyhow::ensure!(!self.resource_key.is_empty(), "mission profile names no resource key");
        for pointer in self
            .resource_key
            .iter()
            .chain([&self.bindings_pointer, &self.input_scope])
        {
            anyhow::ensure!(
                pointer.starts_with('/'),
                "mission profile pointer `{pointer}` must be a JSON Pointer"
            );
        }
        anyhow::ensure!(
            (1..=86_400).contains(&self.maximum_deadline_seconds),
            "mission deadline bound must be between 1 second and 1 day"
        );
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TemplateSymbol {
    pub id: String,
    pub label: String,
    pub catalog_ref: String,
    #[serde(default)]
    pub settings: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TemplateLink {
    pub id: String,
    pub from_symbol_id: String,
    pub from_port: String,
    pub to_symbol_id: String,
    pub to_port: String,
}

/// One form field and the single setting location it owns.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TemplateParameter {
    pub name: String,
    pub symbol_id: String,
    /// RFC 6901 pointer into that symbol's settings, e.g.
    /// `/bindings/receiver/sample_rates_hz`.
    pub pointer: String,
}

impl PackManifest {
    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.schema_version == PACK_SCHEMA_VERSION,
            "pack `{}` uses unsupported schema version {}",
            self.pack_id,
            self.schema_version
        );
        validate_token("pack id", &self.pack_id)?;
        validate_token("pack version", &self.version)?;
        anyhow::ensure!(!self.display_name.trim().is_empty(), "pack display name is empty");
        let mut templates = BTreeSet::new();
        for template in &self.templates {
            anyhow::ensure!(
                templates.insert(template.template_id.as_str()),
                "pack `{}` declares template `{}` twice",
                self.pack_id,
                template.template_id
            );
            template.validate()?;
        }
        Ok(())
    }
}

/// The settings and graph a template application produced.
#[derive(Debug, Clone, PartialEq)]
pub struct TemplateInstance {
    pub symbols: Vec<TemplateSymbol>,
    pub links: Vec<TemplateLink>,
}

impl BlueprintTemplate {
    pub fn validate(&self) -> anyhow::Result<()> {
        validate_token("template id", &self.template_id)?;
        ConfigurationSchema::compile(&self.parameters_schema)?;
        let symbols: BTreeSet<_> = self.symbols.iter().map(|symbol| symbol.id.as_str()).collect();
        anyhow::ensure!(
            symbols.len() == self.symbols.len(),
            "template `{}` repeats a symbol id",
            self.template_id
        );
        let properties = self
            .parameters_schema
            .get("properties")
            .and_then(Value::as_object);
        let mut owned = BTreeSet::new();
        for parameter in &self.parameters {
            anyhow::ensure!(
                symbols.contains(parameter.symbol_id.as_str()),
                "template `{}` parameter `{}` targets unknown symbol `{}`",
                self.template_id,
                parameter.name,
                parameter.symbol_id
            );
            anyhow::ensure!(
                parameter.pointer.starts_with('/') && parameter.pointer.len() > 1,
                "template `{}` parameter `{}` needs a non-root JSON Pointer",
                self.template_id,
                parameter.name
            );
            anyhow::ensure!(
                properties.is_some_and(|properties| properties.contains_key(&parameter.name)),
                "template `{}` parameter `{}` is not declared by its parameters schema",
                self.template_id,
                parameter.name
            );
            anyhow::ensure!(
                owned.insert((&parameter.symbol_id, &parameter.pointer)),
                "template `{}` maps two parameters onto `{}`",
                self.template_id,
                parameter.pointer
            );
        }
        if let Some(mission) = &self.mission {
            mission.validate(&symbols)?;
        }
        // The defaults must already be a complete instance, so a fresh
        // application never depends on a parameter the person left blank.
        self.instantiate(&Map::new(), None)?;
        Ok(())
    }

    /// Applies `parameters` to `base` (an existing revision's symbols and
    /// links) or, when there is none, to the template's own defaults.
    ///
    /// Only supplied parameters are written. Each is checked against its own
    /// property schema, so a value someone set in Engineering Mode for a
    /// parameter that was *not* resubmitted is left exactly as it was, even if
    /// the form could not have expressed it.
    pub fn instantiate(
        &self,
        parameters: &Map<String, Value>,
        base: Option<TemplateInstance>,
    ) -> anyhow::Result<TemplateInstance> {
        for (name, value) in parameters {
            self.check_parameter(name, value)?;
        }

        let mut instance = match base {
            Some(base) => base,
            None => TemplateInstance {
                symbols: self.symbols.clone(),
                links: self.links.clone(),
            },
        };
        for symbol in &self.symbols {
            if !instance.symbols.iter().any(|existing| existing.id == symbol.id) {
                instance.symbols.push(symbol.clone());
            }
        }
        for parameter in &self.parameters {
            let Some(value) = parameters.get(&parameter.name) else {
                continue;
            };
            let symbol = instance
                .symbols
                .iter_mut()
                .find(|symbol| symbol.id == parameter.symbol_id)
                .expect("every template symbol was added above");
            set_pointer(&mut symbol.settings, &parameter.pointer, value.clone())?;
        }
        Ok(instance)
    }

    /// Checks one parameter value against its own property schema.
    pub fn check_parameter(&self, name: &str, value: &Value) -> anyhow::Result<()> {
        let property = self
            .parameters_schema
            .get("properties")
            .and_then(Value::as_object)
            .and_then(|properties| properties.get(name))
            .ok_or_else(|| anyhow::anyhow!("unknown parameter `{name}`"))?;
        let mut schema = property.clone();
        if let Some(object) = schema.as_object_mut() {
            object.insert(
                "$schema".into(),
                Value::String(crate::config_schema::DRAFT_2020_12.into()),
            );
        }
        ConfigurationSchema::compile(&schema)?
            .validate(value)
            .map_err(|error| anyhow::anyhow!("parameter `{name}`: {error}"))
    }

    /// The template's own symbols and links, before any parameter.
    pub fn defaults(&self) -> TemplateInstance {
        TemplateInstance {
            symbols: self.symbols.clone(),
            links: self.links.clone(),
        }
    }

    /// Reads the current value of every parameter from an instance, for a
    /// form opened on an existing revision. Missing locations are omitted.
    pub fn extract(&self, instance: &TemplateInstance) -> Map<String, Value> {
        let mut values = Map::new();
        for parameter in &self.parameters {
            let Some(symbol) = instance
                .symbols
                .iter()
                .find(|symbol| symbol.id == parameter.symbol_id)
            else {
                continue;
            };
            let settings = Value::Object(symbol.settings.clone());
            if let Some(value) = settings.pointer(&parameter.pointer) {
                values.insert(parameter.name.clone(), value.clone());
            }
        }
        values
    }
}

fn set_pointer(root: &mut Map<String, Value>, pointer: &str, value: Value) -> anyhow::Result<()> {
    let tokens: Vec<String> = pointer
        .split('/')
        .skip(1)
        .map(|token| token.replace("~1", "/").replace("~0", "~"))
        .collect();
    let (last, parents) = tokens
        .split_last()
        .ok_or_else(|| anyhow::anyhow!("cannot replace the settings root"))?;
    let mut current = root;
    for token in parents {
        let next = current
            .entry(token.clone())
            .or_insert_with(|| Value::Object(Map::new()));
        current = next
            .as_object_mut()
            .ok_or_else(|| anyhow::anyhow!("`{pointer}` passes through a non-object at `{token}`"))?;
    }
    current.insert(last.clone(), value);
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn template() -> BlueprintTemplate {
        serde_json::from_value(json!({
            "template_id": "capture",
            "mode": "mission",
            "display_name": "Capture",
            "description": "",
            "scope": "public",
            "parameters_schema": {
                "$schema": crate::config_schema::DRAFT_2020_12,
                "type": "object",
                "properties": {
                    "sample_rates_hz": {"type": "array", "minItems": 1, "items": {"type": "number", "minimum": 1000}},
                    "backend": {"enum": ["fixture", "hackrf"]}
                }
            },
            "symbols": [{
                "id": "receiver", "label": "Receiver", "catalog_ref": "catalog/vrf",
                "settings": {"bindings": {"rx": {"backend": "fixture", "sample_rates_hz": [2048000], "gains_db": {}}}}
            }],
            "parameters": [
                {"name": "sample_rates_hz", "symbol_id": "receiver", "pointer": "/bindings/rx/sample_rates_hz"},
                {"name": "backend", "symbol_id": "receiver", "pointer": "/bindings/rx/backend"}
            ]
        }))
        .unwrap()
    }

    #[test]
    fn a_template_instantiates_its_defaults_and_writes_only_supplied_pointers() {
        let template = template();
        assert!(template.validate().is_ok());
        let parameters = json!({"backend": "hackrf"}).as_object().unwrap().clone();
        let instance = template.instantiate(&parameters, None).unwrap();
        assert_eq!(
            instance.symbols[0].settings["bindings"]["rx"]["backend"],
            json!("hackrf")
        );
        assert_eq!(
            instance.symbols[0].settings["bindings"]["rx"]["sample_rates_hz"],
            json!([2048000])
        );
    }

    #[test]
    fn applying_to_an_edited_revision_preserves_engineering_settings() {
        let template = template();
        let mut edited = template.instantiate(&Map::new(), None).unwrap();
        let rx = edited.symbols[0].settings["bindings"]["rx"]
            .as_object_mut()
            .unwrap();
        rx.insert("gains_db".into(), json!({"lna": 16.5, "vga": 20}));
        rx.insert("backend".into(), json!("rtlsdr"));
        edited.symbols[0].settings["bindings"]
            .as_object_mut()
            .unwrap()
            .insert("spare".into(), json!({"backend": "fixture"}));

        // The form opens with what Engineering Mode left, including a value
        // the form's own enum cannot express.
        assert_eq!(template.extract(&edited)["backend"], json!("rtlsdr"));

        let applied = template
            .instantiate(
                json!({"backend": "hackrf"}).as_object().unwrap(),
                Some(edited.clone()),
            )
            .unwrap();
        let settings = &applied.symbols[0].settings;
        assert_eq!(settings["bindings"]["rx"]["backend"], json!("hackrf"));
        assert_eq!(settings["bindings"]["rx"]["gains_db"], json!({"lna": 16.5, "vga": 20}));
        assert_eq!(settings["bindings"]["spare"], json!({"backend": "fixture"}));
    }

    #[test]
    fn invalid_or_unknown_parameters_are_refused() {
        let template = template();
        let invalid = json!({"sample_rates_hz": [12.5]}).as_object().unwrap().clone();
        let error = template.instantiate(&invalid, None).unwrap_err().to_string();
        assert!(error.contains("sample_rates_hz"), "{error}");
        let unknown = json!({"gain": 3}).as_object().unwrap().clone();
        assert!(template.instantiate(&unknown, None).is_err());
    }

    #[test]
    fn a_pointer_through_an_array_is_refused_rather_than_reshaping_it() {
        let mut settings = json!({"rates": [1, 2]}).as_object().unwrap().clone();
        assert!(set_pointer(&mut settings, "/rates/0", json!(3)).is_err());
        assert_eq!(settings["rates"], json!([1, 2]));
    }
}
