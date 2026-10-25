use std::collections::{BTreeMap, BTreeSet};

use crate::{
    catalog,
    proto::{Composition, Diagnostic, Severity},
    services::compose::{
        aux::{comma, settings_block, slug, symbol_anchor},
        proto::Lowering,
        validation::composition::is_entry,
    },
    vgate::ComponentMap,
};

/// Turns a drawing into Valang.
///
/// A link is what creates a blueprint: when A's `records` port feeds B, both
/// sides name the same blueprint, derived from the *producer* so two symbols
/// emitting "records" never collide. That rule is the whole translation —
/// everything else is naming and configuration.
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

    // Blueprints, keyed by the link that creates them.
    let mut writes: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut reads: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for link in &composition.links {
        let Some(producer) = names.get(&link.from_symbol_id) else {
            continue;
        };
        let port = if link.from_port.is_empty() {
            composition
                .symbols
                .iter()
                .find(|symbol| symbol.id == link.from_symbol_id)
                .and_then(|symbol| catalog::find(&symbol.catalog_ref, components))
                .and_then(|release| {
                    let outputs = &release.descriptor.catalog.outputs;
                    (outputs.len() == 1).then(|| outputs[0].name.as_str())
                })
                .unwrap_or("out")
        } else {
            &link.from_port
        };
        let blueprint = format!("{producer}-{}", slug(port, "port"));
        writes
            .entry(link.from_symbol_id.clone())
            .or_default()
            .insert(blueprint.clone());
        reads
            .entry(link.to_symbol_id.clone())
            .or_default()
            .insert(blueprint);
    }

    let mut source = String::new();
    for symbol in &symbols {
        let release = catalog::find(&symbol.catalog_ref, components).ok_or_else(|| Diagnostic {
            code: "catalog_item_unavailable".into(),
            message: format!("“{}” is not currently available.", symbol.label),
            severity: Severity::Error as i32,
            anchor: Some(symbol_anchor(&symbol.id)),
            remedy: "Publish and activate this component in VGate before deploying it.".into(),
        })?;
        let item = &release.descriptor.catalog;
        let component = catalog::component_reference(release);
        let name = &names[&symbol.id];

        source.push_str(&format!("system {name} {{\n"));
        source.push_str("    version: 1.0.0\n");
        source.push_str(&format!("    uses: {component}\n"));
        source.push_str(&format!(
            "    lane: {}\n",
            if item.execution_mode == valle_core::components::ComponentExecutionMode::Resident {
                "service"
            } else {
                "system"
            }
        ));
        source.push_str(&format!("    role: {}\n", item.role));

        let mut read_list = reads.get(&symbol.id).cloned().unwrap_or_default();
        // A source is invoked explicitly; deployment itself does not enqueue
        // work. Its request object gives the scheduler a real input contract.
        if item.inputs.is_empty() {
            read_list.insert(format!("{name}-request"));
        } else if is_entry(composition, &symbol.id) {
            // Nothing upstream: scheduled work carries the declared inputs.
            for port in &item.inputs {
                read_list.insert(port.contract.as_str().to_owned());
            }
        }
        let mut write_list = writes.get(&symbol.id).cloned().unwrap_or_default();
        // Unconnected outputs remain part of the component's contract.
        for port in &item.outputs {
            write_list.insert(format!("{name}-{}", slug(&port.name, "port")));
        }

        if !read_list.is_empty() {
            source.push_str(&format!(
                "    match: {{\n        all: [{}]\n    }}\n",
                comma(&read_list)
            ));
            source.push_str(&format!("    reads: [{}]\n", comma(&read_list)));
        }
        if !write_list.is_empty() {
            source.push_str(&format!("    writes: [{}]\n", comma(&write_list)));
        }
        source.push_str(&format!("    run-on: {}\n", item.default_pool));

        let settings = settings_block(symbol);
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
    source.push_str(&format!(
        "world {world_id} {{\n    version: 1.0.0\n    systems: [{bound}]\n}}\n"
    ));

    let digest = blake3::hash(source.as_bytes()).to_hex().to_string();
    Ok(Lowering {
        source,
        world_id,
        digest,
        system_of: names,
    })
}

#[cfg(test)]
pub fn lower(composition: &Composition) -> Result<Lowering, Diagnostic> {
    lower_with_components(composition, &catalog::test_component_map())
}
