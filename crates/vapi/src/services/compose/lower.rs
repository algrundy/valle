use std::collections::{BTreeMap, BTreeSet};

use crate::{
    catalog,
    catalog::ComponentMap,
    proto::{Composition, Diagnostic, Severity},
    services::compose::{
        aux::{comma, page_index_output, settings_block, slug, symbol_anchor},
        proto::Lowering,
        validation::{aux::resolve_port, composition::is_entry},
    },
};

/// Turns a drawing into Valang.
///
/// Systems read and write the contracts their catalog ports declare, so the
/// bindings Valled compiles authorize exactly what the release accepts and
/// emits. A link is a declared `routes` entry from producer to consumer on the
/// producer port's contract; Valled dispatches only along declared routes.
/// Everything else is naming and lossless configuration.
pub fn lower_with_components(
    composition: &Composition,
    components: &ComponentMap,
) -> Result<Lowering, Diagnostic> {
    let mut names: BTreeMap<String, String> = BTreeMap::new();
    let mut used: BTreeSet<String> = BTreeSet::new();
    let mut symbols: Vec<_> = composition.symbols.iter().collect();
    symbols.sort_by(|left, right| left.id.cmp(&right.id));
    for symbol in &symbols {
        let base = slug(&symbol.label, &symbol.id);
        let mut name = base.clone();
        let mut suffix = 2;
        while !used.insert(name.clone()) {
            name = format!("{base}-{suffix}");
            suffix += 1;
        }
        names.insert(symbol.id.clone(), name);
    }

    let release_of = |symbol_id: &str| {
        composition
            .symbols
            .iter()
            .find(|symbol| symbol.id == symbol_id)
            .and_then(|symbol| catalog::find(&symbol.catalog_ref, components))
    };

    // Routes, keyed by (producer, consumer, contract): the runtime treats
    // those three as one edge, so a second link with the same triple adds
    // nothing.
    let mut routes: BTreeSet<(String, String, String)> = BTreeSet::new();
    let mut fed: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for link in &composition.links {
        let (Some(producer), Some(consumer)) = (
            names.get(&link.from_symbol_id),
            names.get(&link.to_symbol_id),
        ) else {
            continue;
        };
        let Some(port) = release_of(&link.from_symbol_id).and_then(|release| {
            resolve_port(&release.catalog().outputs, &link.from_port, "source").ok()
        }) else {
            continue;
        };
        let contract = port.contract.as_str().to_owned();
        fed.entry(link.to_symbol_id.clone())
            .or_default()
            .insert(contract.clone());
        routes.insert((producer.clone(), consumer.clone(), contract));
    }

    let mut page_index: BTreeSet<(String, String)> = BTreeSet::new();
    let mut source = String::new();
    for symbol in &symbols {
        let release = catalog::find(&symbol.catalog_ref, components).ok_or_else(|| Diagnostic {
            code: "catalog_item_unavailable".into(),
            message: format!("“{}” is not currently available.", symbol.label),
            severity: Severity::Error as i32,
            anchor: Some(symbol_anchor(&symbol.id)),
            remedy: "Publish and activate this component in VGate before deploying it.".into(),
        })?;
        let item = release.catalog();
        let component = catalog::component_reference(release);
        let name = &names[&symbol.id];
        let resident =
            item.execution_mode == valle_core::components::ComponentExecutionMode::Resident;

        source.push_str(&format!("system {name} {{\n"));
        source.push_str("    version: 1.0.0\n");
        source.push_str(&format!("    uses: {component}\n"));
        source.push_str(&format!(
            "    lane: {}\n",
            if resident { "service" } else { "system" }
        ));
        source.push_str(&format!("    role: {}\n", item.role));

        let mut read_list: BTreeSet<String> = fed.get(&symbol.id).cloned().unwrap_or_default();
        if item.inputs.is_empty() {
            // A source is invoked explicitly; deployment itself does not
            // enqueue work. Its request object gives the scheduler a real
            // input contract.
            read_list.insert(format!("{name}-request"));
        } else if is_entry(composition, &symbol.id) || resident {
            // Scheduled work carries the declared inputs. A resident service
            // also accepts its whole declared contract, as its descriptor
            // must be a subset of the binding.
            for port in &item.inputs {
                read_list.insert(port.contract.as_str().to_owned());
            }
        }
        // Every declared output stays part of the binding, connected or not.
        let write_list: BTreeSet<String> = item
            .outputs
            .iter()
            .map(|port| port.contract.as_str().to_owned())
            .collect();

        if !read_list.is_empty() {
            if !resident {
                source.push_str(&format!(
                    "    match: {{\n        all: [{}]\n    }}\n",
                    comma(&read_list)
                ));
            }
            source.push_str(&format!("    reads: [{}]\n", comma(&read_list)));
        }
        if !write_list.is_empty() {
            source.push_str(&format!("    writes: [{}]\n", comma(&write_list)));
        }
        source.push_str(&format!("    run-on: {}\n", item.default_pool));

        if let Some(contract) = page_index_output(symbol, &item.outputs)? {
            page_index.insert((name.clone(), contract));
        }

        let settings = settings_block(&bindings_for_system(symbol, name))?;
        if !settings.is_empty() {
            source.push_str("    with: {\n");
            for line in settings {
                source.push_str(&format!("        {line}\n"));
            }
            source.push_str("    }\n");
        }
        source.push_str("}\n\n");
    }

    // Keep spaces and slug-equivalent composition ids from sharing a runtime.
    let identity = format!(
        "{}:{}{}:{}",
        composition.space_id.len(),
        composition.space_id,
        composition.composition_id.len(),
        composition.composition_id
    );
    let world_id = format!(
        "{}-{}",
        slug(&composition.composition_id, "world"),
        &blake3::hash(identity.as_bytes()).to_hex()[..12]
    );
    let bound = names
        .values()
        .map(|name| format!("{name}@1.0.0"))
        .collect::<Vec<_>>()
        .join(", ");
    source.push_str(&format!("world {world_id} {{\n    version: 1.0.0\n"));
    if let Some(scope) = world_scope(composition)? {
        source.push_str(&format!("    scope: {scope}\n"));
    }
    source.push_str(&format!("    systems: [{bound}]\n"));
    if !routes.is_empty() {
        source.push_str("    routes: [\n");
        for (index, (from, to, contract)) in routes.iter().enumerate() {
            source.push_str(&format!(
                "        {{id: route-{}, from: {from}, to: {to}, contract: {contract}, delivery: direct}}\n",
                index + 1
            ));
        }
        source.push_str("    ]\n");
    }
    // Only an explicit opt-in adds this field, so older compositions lower
    // to the exact source (and digest) they always did.
    if !page_index.is_empty() {
        source.push_str("    page-index: [\n");
        for (from, contract) in &page_index {
            source.push_str(&format!("        {{from: {from}, contract: {contract}}}\n"));
        }
        source.push_str("    ]\n");
    }
    source.push_str("}\n");

    let digest = blake3::hash(source.as_bytes()).to_hex().to_string();
    Ok(Lowering {
        source,
        world_id,
        digest,
        system_of: names,
    })
}

/// Composition-wide `scope` (`public` or `tenant`). Absent keeps Valang's
/// tenant default and the exact source older compositions lowered to.
pub fn world_scope(composition: &Composition) -> Result<Option<&'static str>, Diagnostic> {
    use prost_types::value::Kind;

    let Some(value) = composition
        .settings
        .as_ref()
        .and_then(|settings| settings.fields.get("scope"))
    else {
        return Ok(None);
    };
    match &value.kind {
        Some(Kind::StringValue(scope)) if scope == "public" => Ok(Some("public")),
        Some(Kind::StringValue(scope)) if scope == "tenant" => Ok(Some("tenant")),
        _ => Err(Diagnostic {
            code: "invalid_world_scope".into(),
            message: "The composition's data scope must be `public` or `tenant`.".into(),
            severity: Severity::Error as i32,
            anchor: None,
            remedy: "Choose public or tenant visibility for this world.".into(),
        }),
    }
}

/// A binding keyed by its symbol's own id belongs to that symbol's system;
/// runtimes select bindings by system name, which lowering derives from the
/// label. Re-key it so a renamed symbol keeps its binding. Bindings under any
/// other key, or when the system name is already taken, are left as written.
fn bindings_for_system(symbol: &crate::proto::Symbol, name: &str) -> crate::proto::Symbol {
    use prost_types::value::Kind;
    let mut symbol = symbol.clone();
    if symbol.id == name {
        return symbol;
    }
    let Some(Kind::StructValue(bindings)) = symbol
        .settings
        .as_mut()
        .and_then(|settings| settings.fields.get_mut("bindings"))
        .and_then(|value| value.kind.as_mut())
    else {
        return symbol;
    };
    if !bindings.fields.contains_key(name) {
        if let Some(binding) = bindings.fields.remove(&symbol.id) {
            bindings.fields.insert(name.to_owned(), binding);
        }
    }
    symbol
}

#[cfg(test)]
pub fn lower(composition: &Composition) -> Result<Lowering, Diagnostic> {
    lower_with_components(composition, &catalog::test_component_map())
}
