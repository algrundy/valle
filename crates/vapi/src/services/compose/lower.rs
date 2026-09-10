use std::collections::{BTreeMap, BTreeSet};

use crate::{
    catalog,
    proto::{Composition, Diagnostic, Severity},
    services::compose::{
        aux::{comma, settings_block, slug, symbol_anchor},
        proto::Lowering,
    },
};

/// Turns a drawing into Valang.
///
/// A link is what creates a blueprint: when A's `records` port feeds B, both
/// sides name the same blueprint, derived from the *producer* so two symbols
/// emitting "records" never collide. That rule is the whole translation —
/// everything else is naming and configuration.
pub fn lower(composition: &Composition) -> Result<Lowering, Diagnostic> {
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
            "out"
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
        let item = catalog::find(&symbol.catalog_ref).ok_or_else(|| Diagnostic {
            code: "unfilled_symbol".into(),
            message: format!("“{}” has no source chosen.", symbol.label),
            severity: Severity::Error as i32,
            anchor: Some(symbol_anchor(&symbol.id)),
            remedy: "Pick what this symbol runs in the inspector.".into(),
        })?;
        let name = &names[&symbol.id];

        source.push_str(&format!("system {name} {{\n"));
        source.push_str("    version: 1.0.0\n");
        source.push_str(&format!("    uses: {}\n", item.component));
        source.push_str(&format!(
            "    lane: {}\n",
            if item.resident { "service" } else { "system" }
        ));
        source.push_str(&format!("    role: {}\n", item.role));

        let read_list = reads.get(&symbol.id).cloned().unwrap_or_default();
        let write_list = writes.get(&symbol.id).cloned().unwrap_or_default();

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
        source.push_str(&format!("    run-on: {}\n", item.pool));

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

    let world_id = slug(&composition.composition_id, "world");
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
