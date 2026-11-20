//! Mode → blueprint: pack templates applied to saved compositions.
//!
//! A mode never builds its own execution path. It turns form parameters into
//! settings of an ordinary `Composition` revision, which is then planned,
//! deployed and inspected exactly like a drawing from the builder. Applied to
//! an existing revision, only the supplied parameters' settings change;
//! symbols, links and settings added in Engineering Mode are kept as they are.

use serde_json::{Map, Value};
use valle_core::packs::{BlueprintTemplate, TemplateInstance, TemplateLink, TemplateScope, TemplateSymbol};

use crate::{
    catalog::{self, ComponentMap, json_to_struct, struct_to_json},
    proto::{self, Composition, Link, Symbol, SymbolKind},
};

pub fn instance_of(composition: &Composition) -> TemplateInstance {
    TemplateInstance {
        symbols: composition
            .symbols
            .iter()
            .map(|symbol| TemplateSymbol {
                id: symbol.id.clone(),
                label: symbol.label.clone(),
                catalog_ref: symbol.catalog_ref.clone(),
                settings: symbol.settings.as_ref().map(struct_to_json).unwrap_or_default(),
            })
            .collect(),
        links: composition
            .links
            .iter()
            .map(|link| TemplateLink {
                id: link.id.clone(),
                from_symbol_id: link.from_symbol_id.clone(),
                from_port: link.from_port.clone(),
                to_symbol_id: link.to_symbol_id.clone(),
                to_port: link.to_port.clone(),
            })
            .collect(),
    }
}

/// The composition an applied template saves. Symbols that already existed
/// keep their kind and annotation; new ones take their catalog entry's kind.
pub fn composition_of(
    instance: &TemplateInstance,
    template: &BlueprintTemplate,
    base: Option<&Composition>,
    components: &ComponentMap,
    space_id: &str,
    composition_id: &str,
    title: &str,
) -> Composition {
    let existing = |id: &str| base.and_then(|base| base.symbols.iter().find(|symbol| symbol.id == id));
    let mut settings = base
        .and_then(|base| base.settings.as_ref())
        .map(struct_to_json)
        .unwrap_or_default();
    settings.insert(
        "scope".into(),
        Value::String(
            match template.scope {
                TemplateScope::Public => "public",
                TemplateScope::Tenant => "tenant",
            }
            .into(),
        ),
    );
    Composition {
        composition_version: crate::services::compose::validation::aux::COMPOSITION_VERSION,
        space_id: space_id.to_owned(),
        composition_id: composition_id.to_owned(),
        title: if title.trim().is_empty() {
            base.map(|base| base.title.clone())
                .unwrap_or_else(|| template.display_name.clone())
        } else {
            title.to_owned()
        },
        symbols: instance
            .symbols
            .iter()
            .map(|symbol| {
                let kind = existing(&symbol.id).map(|old| old.kind).unwrap_or_else(|| {
                    catalog::find(&symbol.catalog_ref, components)
                        .map(catalog::declared_symbol_kind)
                        .unwrap_or(SymbolKind::Service) as i32
                });
                Symbol {
                    id: symbol.id.clone(),
                    kind,
                    label: symbol.label.clone(),
                    catalog_ref: symbol.catalog_ref.clone(),
                    settings: Some(json_to_struct(&symbol.settings)),
                    annotation: existing(&symbol.id)
                        .map(|old| old.annotation.clone())
                        .unwrap_or_default(),
                    source_url: None,
                }
            })
            .collect(),
        links: instance
            .links
            .iter()
            .map(|link| Link {
                id: link.id.clone(),
                from_symbol_id: link.from_symbol_id.clone(),
                to_symbol_id: link.to_symbol_id.clone(),
                from_port: link.from_port.clone(),
                to_port: link.to_port.clone(),
            })
            .collect(),
        settings: Some(json_to_struct(&settings)),
    }
}

/// Parameters whose current value the mode form cannot express.
pub fn advanced_parameters(template: &BlueprintTemplate, values: &Map<String, Value>) -> Vec<String> {
    values
        .iter()
        .filter(|(name, value)| template.check_parameter(name, value).is_err())
        .map(|(name, _)| name.clone())
        .collect()
}

pub fn summary(pack_id: &str, template: &BlueprintTemplate) -> proto::BlueprintTemplate {
    proto::BlueprintTemplate {
        pack_id: pack_id.to_owned(),
        template_id: template.template_id.clone(),
        mode: match template.mode {
            valle_core::packs::ModeId::Mission => "mission",
            valle_core::packs::ModeId::Intelligence => "intelligence",
        }
        .into(),
        display_name: template.display_name.clone(),
        description: template.description.clone(),
        parameters_schema_json: template.parameters_schema.to_string(),
        required_catalog_refs: template
            .symbols
            .iter()
            .map(|symbol| symbol.catalog_ref.clone())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect(),
        defaults: Some(json_to_struct(&template.extract(&template.defaults()))),
        mission_request_schema_json: template
            .mission
            .as_ref()
            .map(|mission| mission.request_schema.to_string())
            .unwrap_or_default(),
        maximum_deadline_seconds: template
            .mission
            .as_ref()
            .map(|mission| mission.maximum_deadline_seconds)
            .unwrap_or_default(),
    }
}
