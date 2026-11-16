use std::collections::{BTreeMap, BTreeSet};

use crate::{
    catalog,
    catalog::ComponentMap,
    proto::{Composition, Diagnostic, Severity, Symbol as ProtoSymbol},
    services::compose::{
        aux::{is_blank, symbol_anchor},
        feedback::feedback_link_ids,
        validation::{
            aux::{
                COMPOSITION_VERSION, error_diagnostic, link_anchor, resolve_port, setting_anchor,
            },
            settings::validate_setting_value,
        },
    },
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
        let item = &release.catalog();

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
                if supplied_name == crate::services::compose::aux::PAGE_INDEX_SETTING {
                    continue;
                }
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

        if let Err(problem) =
            crate::services::compose::aux::page_index_output(symbol, &item.outputs)
        {
            diagnostics.push(problem);
        }

        // Every supplied value must survive lowering exactly; anything that
        // would be dropped or misread is refused here, by path.
        if let Some(settings) = &symbol.settings {
            for (name, value) in &settings.fields {
                if let Err(problem) = crate::services::compose::aux::render_setting(
                    value,
                    &format!("/{}", name.replace('~', "~0").replace('/', "~1")),
                ) {
                    diagnostics.push(problem.diagnostic(symbol, name));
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
    // Distinct from `fed_inputs`: a `duplicate_connection` (same 4-tuple
    // twice) is caught separately, but a `!multiple` input fed by two
    // *different* upstream ports is a cardinality violation, not a
    // duplicate, so it needs its own count rather than a presence set.
    let mut input_feed_counts = BTreeMap::<(String, String), u32>::new();
    // Links that passed every other check, kept so feedback can be reported
    // against the precise return wire rather than the entire cycle.
    let mut accepted_edges = Vec::<(&str, &str, &str)>::new();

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
        let source_item = &source_release.catalog();
        let destination_item = &destination_release.catalog();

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
        *input_feed_counts
            .entry((destination.id.clone(), destination_port.name.clone()))
            .or_insert(0) += 1;
        accepted_edges.push((
            link.id.as_str(),
            source.id.as_str(),
            destination.id.as_str(),
        ));
    }

    // ---------------------------------------------------------------
    // Feedback links may be saved as drafts, but the runtime has no result
    // consumer/router yet. Do not claim such a plan is deployable.
    // ---------------------------------------------------------------

    for link_id in feedback_link_ids(&accepted_edges) {
        diagnostics.push(error_diagnostic(
            "feedback_routing_unavailable",
            "This return connection cannot run yet.",
            "Keep it in the draft; deployment needs an output router with exact deduplication and an iteration limit.",
            Some(link_anchor(link_id)),
        ));
    }

    // ---------------------------------------------------------------
    // Required inputs and input cardinality
    // ---------------------------------------------------------------

    for symbol in composition.symbols.iter() {
        let Some(release) = catalog::find(&symbol.catalog_ref, components) else {
            continue;
        };
        let item = &release.catalog();
        // A symbol nothing feeds is where work enters the drawing: its inputs
        // arrive through scheduling, the way an input-less source's request
        // does. Lowering declares them as the system's reads.
        let entry = is_entry(composition, &symbol.id);

        for port in item.inputs.iter() {
            let key = (symbol.id.clone(), port.name.clone());

            if port.required && !fed_inputs.contains(&key) && entry {
                diagnostics.push(Diagnostic {
                    code: "scheduled_input".into(),
                    message: format!(
                        "“{}” takes {} from scheduled work.",
                        symbol.label,
                        port.label.to_ascii_lowercase()
                    ),
                    severity: Severity::Info as i32,
                    anchor: Some(symbol_anchor(&symbol.id)),
                    remedy: format!(
                        "After deploying, submit work carrying `{}`, or connect a source.",
                        port.contract.as_str()
                    ),
                });
            } else if port.required && !fed_inputs.contains(&key) {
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

            let feed_count = input_feed_counts.get(&key).copied().unwrap_or(0);
            if !port.multiple && feed_count > 1 {
                diagnostics.push(error_diagnostic(
                    "input_overconnected",
                    format!(
                        "“{}” only accepts one connection into {}.",
                        symbol.label,
                        port.label.to_ascii_lowercase()
                    ),
                    "Remove one of the connections.",
                    Some(symbol_anchor(&symbol.id)),
                ));
            }
        }

        // Routed delivery carries one output per downstream job. A job that
        // needs two required inputs at once (e.g. RF analysis of a capture
        // manifest and its IQ) would be dispatched half-filled and fail.
        let routed_required = item
            .inputs
            .iter()
            .filter(|port| {
                port.required && fed_inputs.contains(&(symbol.id.clone(), port.name.clone()))
            })
            .count();
        let required = item.inputs.iter().filter(|port| port.required).count();
        if routed_required > 0 && required > 1 {
            diagnostics.push(error_diagnostic(
                "multi_input_join_unavailable",
                format!(
                    "“{}” needs {required} inputs together, but connections deliver one at a time.",
                    symbol.label
                ),
                "Leave it unconnected and schedule it with all inputs, or wait for joined routing.",
                Some(symbol_anchor(&symbol.id)),
            ));
        }
    }

    diagnostics
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::{Link, SymbolKind};

    fn symbol(id: &str, catalog_ref: &str, kind: SymbolKind) -> ProtoSymbol {
        ProtoSymbol {
            id: id.into(),
            kind: kind as i32,
            label: id.into(),
            catalog_ref: catalog_ref.into(),
            annotation: String::new(),
            source_url: None,
            settings: None,
        }
    }

    fn link(id: &str, from: &str, from_port: &str, to: &str, to_port: &str) -> Link {
        Link {
            id: id.into(),
            from_symbol_id: from.into(),
            to_symbol_id: to.into(),
            from_port: from_port.into(),
            to_port: to_port.into(),
        }
    }

    fn composition(symbols: Vec<ProtoSymbol>, links: Vec<Link>) -> Composition {
        Composition {
            composition_version: COMPOSITION_VERSION,
            space_id: "test-space".into(),
            composition_id: "test-composition".into(),
            title: "Test".into(),
            symbols,
            links,
            settings: None,
        }
    }

    fn codes(diagnostics: &[Diagnostic]) -> Vec<&str> {
        diagnostics.iter().map(|d| d.code.as_str()).collect()
    }

    fn validate(symbols: Vec<ProtoSymbol>, links: Vec<Link>) -> Vec<Diagnostic> {
        validate_composition(&composition(symbols, links), &catalog::test_component_map())
    }

    #[test]
    fn omitted_sole_port_resolves_backward_compatibly() {
        let diagnostics = validate(
            vec![
                symbol("a", "catalog/sec-edgar-target", SymbolKind::Target),
                symbol("b", "catalog/filing-extractor", SymbolKind::Extractor),
            ],
            vec![link("l1", "a", "", "b", "documents")],
        );

        assert!(
            !codes(&diagnostics).contains(&"invalid_source_port"),
            "{diagnostics:#?}"
        );
    }

    #[test]
    fn dangling_source_is_rejected() {
        let diagnostics = validate(
            vec![symbol(
                "b",
                "catalog/filing-extractor",
                SymbolKind::Extractor,
            )],
            vec![link("l1", "missing", "documents", "b", "documents")],
        );

        assert!(
            codes(&diagnostics).contains(&"dangling_link"),
            "{diagnostics:#?}"
        );
    }

    #[test]
    fn self_link_is_rejected() {
        let diagnostics = validate(
            vec![symbol(
                "a",
                "catalog/filing-extractor",
                SymbolKind::Extractor,
            )],
            vec![link("l1", "a", "records", "a", "documents")],
        );

        assert!(
            codes(&diagnostics).contains(&"self_link"),
            "{diagnostics:#?}"
        );
    }

    #[test]
    fn mismatched_contract_is_rejected() {
        let diagnostics = validate(
            vec![
                symbol("a", "catalog/sec-edgar-target", SymbolKind::Target),
                symbol("b", "catalog/text-indexer", SymbolKind::Indexer),
            ],
            // `a` produces filing.documents; `b` wants document.text.
            vec![link("l1", "a", "documents", "b", "text")],
        );

        assert!(
            codes(&diagnostics).contains(&"incompatible_connection"),
            "{diagnostics:#?}"
        );
    }

    #[test]
    fn two_distinct_port_pairs_between_the_same_symbols_are_both_accepted() {
        let diagnostics = validate(
            vec![
                symbol(
                    "extractor",
                    "catalog/filing-extractor",
                    SymbolKind::Extractor,
                ),
                symbol("review", "catalog/filing-review", SymbolKind::Indexer),
            ],
            vec![
                link("l1", "extractor", "records", "review", "records"),
                link("l2", "extractor", "text", "review", "text"),
            ],
        );

        assert!(
            !codes(&diagnostics).contains(&"duplicate_connection"),
            "{diagnostics:#?}"
        );
        assert!(
            !codes(&diagnostics).contains(&"incompatible_connection"),
            "{diagnostics:#?}"
        );
    }

    #[test]
    fn a_non_multiple_input_fed_twice_is_rejected() {
        let diagnostics = validate(
            vec![
                symbol("e1", "catalog/filing-extractor", SymbolKind::Extractor),
                symbol("e2", "catalog/filing-extractor", SymbolKind::Extractor),
                symbol("compiler", "catalog/fact-compiler", SymbolKind::Fact),
            ],
            vec![
                link("l1", "e1", "records", "compiler", "records"),
                link("l2", "e2", "records", "compiler", "records"),
            ],
        );

        assert!(
            codes(&diagnostics).contains(&"input_overconnected"),
            "{diagnostics:#?}"
        );
    }

    #[test]
    fn a_multiple_input_fed_by_several_sources_is_accepted() {
        let diagnostics = validate(
            vec![
                symbol("c1", "catalog/fact-compiler", SymbolKind::Fact),
                symbol("c2", "catalog/fact-compiler", SymbolKind::Fact),
                symbol("store", "catalog/fact-store", SymbolKind::Service),
            ],
            vec![
                link("l1", "c1", "facts", "store", "facts"),
                link("l2", "c2", "facts", "store", "facts"),
            ],
        );

        assert!(
            !codes(&diagnostics).contains(&"input_overconnected"),
            "{diagnostics:#?}"
        );
    }

    #[test]
    fn a_feedback_link_is_saved_but_not_deployable_without_a_router() {
        let diagnostics = validate(
            vec![
                symbol("a", "catalog/relay", SymbolKind::Service),
                symbol("b", "catalog/relay", SymbolKind::Service),
            ],
            vec![
                link("l1", "a", "out", "b", "in"),
                link("l2", "b", "out", "a", "in"),
            ],
        );

        let feedback = diagnostics
            .iter()
            .filter(|d| d.code == "feedback_routing_unavailable")
            .collect::<Vec<_>>();
        assert_eq!(feedback.len(), 1, "{diagnostics:#?}");
        assert_eq!(
            feedback[0].anchor.as_ref().unwrap().target,
            Some(crate::proto::anchor::Target::LinkId("l2".into()))
        );
    }

    #[test]
    fn an_edge_leaving_a_cycle_is_not_feedback() {
        let edges = vec![
            ("cycle-a-b", "a", "b"),
            ("cycle-b-a", "b", "a"),
            ("tail-b-c", "b", "c"),
            ("tail-c-d", "c", "d"),
        ];

        assert_eq!(feedback_link_ids(&edges), BTreeSet::from(["cycle-b-a"]));
    }

    #[test]
    fn an_acyclic_chain_has_no_cycle_diagnostic() {
        let diagnostics = validate(
            vec![
                symbol("a", "catalog/sec-edgar-target", SymbolKind::Target),
                symbol("b", "catalog/filing-extractor", SymbolKind::Extractor),
            ],
            vec![link("l1", "a", "documents", "b", "documents")],
        );

        assert!(
            !codes(&diagnostics).contains(&"feedback_routing_unavailable"),
            "{diagnostics:#?}"
        );
    }
}

/// No link points at this symbol, so scheduled work is its only input.
pub fn is_entry(composition: &Composition, symbol_id: &str) -> bool {
    !composition
        .links
        .iter()
        .any(|link| link.to_symbol_id == symbol_id)
}
