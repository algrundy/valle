use std::collections::{BTreeMap, BTreeSet};

use crate::{
    catalog,
    proto::{Composition, Diagnostic, Symbol as ProtoSymbol},
    services::compose::{
        aux::{is_blank, symbol_anchor},
        validation::{
            aux::{
                COMPOSITION_VERSION, error_diagnostic, link_anchor, resolve_port, setting_anchor,
            },
            settings::validate_setting_value,
        },
    },
    vgate::ComponentMap,
};

pub fn validate_composition(
    composition: &Composition,
    components: &ComponentMap,
) -> Vec<Diagnostic> {
    use crate::proto::SymbolKind;

    let mut diagnostics = Vec::new();

    // ---------------------------------------------------------------
    // Composition metadata
    // ---------------------------------------------------------------

    if composition.composition_version != COMPOSITION_VERSION {
        diagnostics.push(error_diagnostic(
            "unsupported_composition_version",
            format!(
                "Composition version {} is not supported.",
                composition.composition_version
            ),
            format!("Use composition version {COMPOSITION_VERSION}."),
            None,
        ));
    }

    if composition.space_id.trim().is_empty() {
        diagnostics.push(error_diagnostic(
            "missing_space_id",
            "The composition has no space.",
            "Choose the space where this world belongs.",
            None,
        ));
    }

    if composition.composition_id.trim().is_empty() {
        diagnostics.push(error_diagnostic(
            "missing_composition_id",
            "The composition has no stable identifier.",
            "Save the composition before deploying it.",
            None,
        ));
    }

    if composition.symbols.is_empty() {
        diagnostics.push(error_diagnostic(
            "empty_composition",
            "Nothing has been placed yet.",
            "Add a root to begin.",
            None,
        ));

        return diagnostics;
    }

    // ---------------------------------------------------------------
    // Symbols
    // ---------------------------------------------------------------

    let mut symbols = BTreeMap::<&str, &ProtoSymbol>::new();

    for symbol in &composition.symbols {
        if symbol.id.trim().is_empty() {
            diagnostics.push(error_diagnostic(
                "missing_symbol_id",
                "A symbol has no stable identifier.",
                "Remove the symbol and add it again.",
                None,
            ));
            continue;
        }

        if symbols.insert(symbol.id.as_str(), symbol).is_some() {
            diagnostics.push(error_diagnostic(
                "duplicate_symbol_id",
                format!("More than one symbol uses the id `{}`.", symbol.id),
                "Remove the duplicate symbol and add it again.",
                Some(symbol_anchor(&symbol.id)),
            ));
            continue;
        }

        let declared_kind = match SymbolKind::try_from(symbol.kind) {
            Ok(SymbolKind::Unspecified) | Err(_) => {
                diagnostics.push(error_diagnostic(
                    "invalid_symbol_kind",
                    format!("“{}” has no valid symbol kind.", symbol.label),
                    "Remove the symbol and add it again from the catalog.",
                    Some(symbol_anchor(&symbol.id)),
                ));
                None
            }
            Ok(kind) => Some(kind),
        };

        if symbol.catalog_ref.trim().is_empty() {
            diagnostics.push(error_diagnostic(
                "unfilled_symbol",
                format!("“{}” has no source chosen.", symbol.label),
                "Pick what this symbol runs in the inspector.",
                Some(symbol_anchor(&symbol.id)),
            ));
            continue;
        }

        let Some(release) = catalog::find(&symbol.catalog_ref, components) else {
            diagnostics.push(error_diagnostic(
                "catalog_item_unavailable",
                format!("“{}” is not currently available.", symbol.label),
                "Publish and activate this component in VGate before deploying it.",
                Some(symbol_anchor(&symbol.id)),
            ));
            continue;
        };
        let item = &release.descriptor.catalog;

        if let Some(declared_kind) = declared_kind
            && declared_kind != catalog::declared_symbol_kind(release)
        {
            diagnostics.push(error_diagnostic(
                "symbol_kind_mismatch",
                format!(
                    "“{}” is marked as {:?}, but its catalog entry is {:?}.",
                    symbol.label,
                    declared_kind,
                    catalog::declared_symbol_kind(release)
                ),
                "Remove the symbol and add it again from the catalog.",
                Some(symbol_anchor(&symbol.id)),
            ));
        }

        // Reject settings that are not declared by the catalog entry.
        if let Some(settings) = &symbol.settings {
            for supplied_name in settings.fields.keys() {
                if !item
                    .configuration
                    .iter()
                    .any(|field| &field.name == supplied_name)
                {
                    diagnostics.push(error_diagnostic(
                        "unknown_setting",
                        format!(
                            "“{}” contains the unknown setting `{supplied_name}`.",
                            symbol.label
                        ),
                        "Remove the setting and configure the symbol again.",
                        Some(setting_anchor(symbol, supplied_name)),
                    ));
                }
            }
        }

        // Validate required settings and every optional setting supplied.
        for field in &item.configuration {
            let value = symbol
                .settings
                .as_ref()
                .and_then(|settings| settings.fields.get(&field.name));

            if let Err(error) = validate_setting_value(field, value) {
                let missing_or_blank = value.map(is_blank).unwrap_or(true);

                diagnostics.push(error_diagnostic(
                    if missing_or_blank {
                        "missing_setting"
                    } else {
                        "invalid_setting"
                    },
                    if missing_or_blank {
                        format!(
                            "“{}” needs {}.",
                            symbol.label,
                            field.label.to_ascii_lowercase()
                        )
                    } else {
                        format!(
                            "“{}” has an invalid value for {}.",
                            symbol.label,
                            field.label.to_ascii_lowercase()
                        )
                    },
                    if missing_or_blank {
                        field.description.to_owned()
                    } else {
                        format!("{} ({error})", field.description)
                    },
                    Some(setting_anchor(symbol, &field.name)),
                ));
            }
        }
    }

    // ---------------------------------------------------------------
    // Links and ports
    // ---------------------------------------------------------------

    let mut link_ids = BTreeSet::<&str>::new();
    let mut connections = BTreeSet::<(String, String, String, String)>::new();
    let mut fed_inputs = BTreeSet::<(String, String)>::new();

    for link in &composition.links {
        if link.id.trim().is_empty() {
            diagnostics.push(error_diagnostic(
                "missing_link_id",
                "A connection has no stable identifier.",
                "Remove the connection and draw it again.",
                None,
            ));
        } else if !link_ids.insert(link.id.as_str()) {
            diagnostics.push(error_diagnostic(
                "duplicate_link_id",
                format!("More than one connection uses the id `{}`.", link.id),
                "Remove the duplicate connection and draw it again.",
                Some(link_anchor(&link.id)),
            ));
        }

        let Some(source) = symbols.get(link.from_symbol_id.as_str()).copied() else {
            diagnostics.push(error_diagnostic(
                "dangling_link",
                "A connection has no source symbol.",
                "Remove the connection and draw it again.",
                Some(link_anchor(&link.id)),
            ));
            continue;
        };

        let Some(destination) = symbols.get(link.to_symbol_id.as_str()).copied() else {
            diagnostics.push(error_diagnostic(
                "dangling_link",
                "A connection has no destination symbol.",
                "Remove the connection and draw it again.",
                Some(link_anchor(&link.id)),
            ));
            continue;
        };

        if source.id == destination.id {
            diagnostics.push(error_diagnostic(
                "self_link",
                format!("“{}” is connected to itself.", source.label),
                "Connect it to a different symbol.",
                Some(link_anchor(&link.id)),
            ));
            continue;
        }

        let Some(source_release) = catalog::find(&source.catalog_ref, components) else {
            continue;
        };
        let Some(destination_release) = catalog::find(&destination.catalog_ref, components) else {
            continue;
        };
        let source_item = &source_release.descriptor.catalog;
        let destination_item = &destination_release.descriptor.catalog;

        let source_port = match resolve_port(&source_item.outputs, &link.from_port, "source") {
            Ok(port) => port,
            Err(error) => {
                diagnostics.push(error_diagnostic(
                    "invalid_source_port",
                    format!("The connection from “{}” is invalid.", source.label),
                    error.to_string(),
                    Some(link_anchor(&link.id)),
                ));
                continue;
            }
        };

        let destination_port =
            match resolve_port(&destination_item.inputs, &link.to_port, "destination") {
                Ok(port) => port,
                Err(error) => {
                    diagnostics.push(error_diagnostic(
                        "invalid_destination_port",
                        format!("The connection into “{}” is invalid.", destination.label),
                        error.to_string(),
                        Some(link_anchor(&link.id)),
                    ));
                    continue;
                }
            };

        if source_port.contract != destination_port.contract {
            diagnostics.push(error_diagnostic(
                "incompatible_connection",
                format!(
                    "{} cannot feed {}.",
                    source_port.label, destination_port.label
                ),
                format!(
                    "Connect an output carrying `{}` to this `{}` input.",
                    destination_port.contract.as_str(),
                    destination_port.label
                ),
                Some(link_anchor(&link.id)),
            ));
            continue;
        }

        let connection = (
            source.id.clone(),
            source_port.name.clone(),
            destination.id.clone(),
            destination_port.name.clone(),
        );

        if !connections.insert(connection) {
            diagnostics.push(error_diagnostic(
                "duplicate_connection",
                format!(
                    "“{}” is already connected to “{}” in the same way.",
                    source.label, destination.label
                ),
                "Remove the duplicate connection.",
                Some(link_anchor(&link.id)),
            ));
            continue;
        }

        fed_inputs.insert((destination.id.clone(), destination_port.name.clone()));
    }

    // ---------------------------------------------------------------
    // Required inputs
    // ---------------------------------------------------------------

    for symbol in composition.symbols.iter() {
        let Some(release) = catalog::find(&symbol.catalog_ref, components) else {
            continue;
        };
        let item = &release.descriptor.catalog;

        for port in item.inputs.iter().filter(|port| port.required) {
            let fed = fed_inputs.contains(&(symbol.id.clone(), port.name.to_owned()));

            if !fed {
                diagnostics.push(error_diagnostic(
                    "unfed_input",
                    format!(
                        "“{}” has nothing feeding {}.",
                        symbol.label,
                        port.label.to_ascii_lowercase()
                    ),
                    format!(
                        "Connect something that produces `{}`.",
                        port.contract.as_str()
                    ),
                    Some(symbol_anchor(&symbol.id)),
                ));
            }
        }
    }

    diagnostics
}
