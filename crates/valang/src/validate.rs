use crate::{
    compiler::{AuthorPlane, list},
    error::CompileError,
    parser::ParsedDeclaration,
};
use std::collections::{BTreeMap, BTreeSet};

pub fn validate(
    declarations: &[ParsedDeclaration],
    source: &str,
    plane: AuthorPlane,
) -> Result<(), CompileError> {
    let allowed = match plane {
        AuthorPlane::System => ["component", "system", "world"].as_slice(),
        AuthorPlane::Query => ["query"].as_slice(),
        AuthorPlane::Workspace => [].as_slice(),
    };
    let mut ids = BTreeSet::new();
    for declaration in declarations {
        if !allowed.contains(&declaration.kind.as_str()) {
            return failure(
                declaration,
                source,
                format!(
                    "`{}` declarations do not belong to the {plane:?} plane",
                    declaration.kind
                ),
            );
        }
        if !ids.insert((declaration.kind.as_str(), declaration.name.as_str())) {
            return failure(
                declaration,
                source,
                format!("duplicate {} `{}`", declaration.kind, declaration.name),
            );
        }
    }

    match plane {
        AuthorPlane::System => validate_system_manifest(declarations, source),
        AuthorPlane::Query => validate_queries(declarations, source),
        AuthorPlane::Workspace => Ok(()),
    }
}

fn validate_system_manifest(
    declarations: &[ParsedDeclaration],
    source: &str,
) -> Result<(), CompileError> {
    let mut components = BTreeMap::new();
    let mut systems = BTreeMap::new();

    for declaration in declarations {
        match declaration.kind.as_str() {
            "component" => {
                required(declaration, source, &["version", "schema"])?;
                components.insert(declaration.name.as_str(), declaration);
            }
            "system" => {
                required(
                    declaration,
                    source,
                    &["version", "implements", "reads", "writes"],
                )?;
                systems.insert(declaration.name.as_str(), declaration);
            }
            "world" => required(declaration, source, &["version", "systems"])?,
            _ => unreachable!(),
        }
    }

    for system in systems.values() {
        let query = positive_query(system);
        if query.is_empty() {
            return failure(
                system,
                source,
                "system requires at least one `all` or `any` query component".into(),
            );
        }
        let none = values(system, "none");
        if query.iter().any(|component| none.contains(component)) {
            return failure(
                system,
                source,
                "system query includes and excludes the same component".into(),
            );
        }
        let changed = values(system, "changed");
        if !changed.is_subset(&query) {
            return failure(
                system,
                source,
                "changed components must also occur in `all` or `any`".into(),
            );
        }
        let reads = values(system, "reads");
        let writes = values(system, "writes");
        if writes.is_empty() {
            return failure(
                system,
                source,
                "system must declare at least one component write".into(),
            );
        }
        let access = reads.union(&writes).cloned().collect::<BTreeSet<_>>();
        if !query.is_subset(&access) {
            return failure(
                system,
                source,
                "system query accesses a component absent from `reads` and `writes`".into(),
            );
        }
        for component in query.union(&none).chain(reads.union(&writes)) {
            if !components.contains_key(component.as_str()) {
                return failure(
                    system,
                    source,
                    format!("system references unknown component `{component}`"),
                );
            }
        }
    }

    for world in declarations
        .iter()
        .filter(|declaration| declaration.kind == "world")
    {
        for binding in values(world, "systems") {
            let (name, version) = binding.rsplit_once('@').ok_or_else(|| {
                CompileError::new(
                    "world system bindings require `name@version`",
                    source,
                    world.location.offset,
                )
            })?;
            let Some(system) = systems.get(name) else {
                return failure(
                    world,
                    source,
                    format!("world references unknown system `{name}`"),
                );
            };
            if field(system, "version") != Some(version) {
                return failure(
                    world,
                    source,
                    format!("system `{name}` is not declared at version `{version}`"),
                );
            }
        }
    }
    Ok(())
}

fn validate_queries(declarations: &[ParsedDeclaration], source: &str) -> Result<(), CompileError> {
    for query in declarations {
        required(query, source, &["world", "select"])?;
        if positive_query(query).is_empty() {
            return failure(
                query,
                source,
                "query requires at least one `all` or `any` component".into(),
            );
        }
        let limit = field(query, "limit").unwrap_or("100").parse::<u32>().ok();
        if !matches!(limit, Some(1..=1000)) {
            return failure(
                query,
                source,
                "query limit must be between 1 and 1000".into(),
            );
        }
        for predicate in values(query, "where") {
            let parts = predicate.split('|').collect::<Vec<_>>();
            if parts.len() != 4 || parts.iter().any(|part| part.trim().is_empty()) {
                return failure(
                    query,
                    source,
                    "query predicates require `component|field|operator|value`".into(),
                );
            }
        }
        for order in values(query, "order_by") {
            let Some((field, direction)) = order.rsplit_once('|') else {
                return failure(
                    query,
                    source,
                    "query ordering requires `field|asc` or `field|desc`".into(),
                );
            };
            if field.is_empty() || !matches!(direction, "asc" | "desc") {
                return failure(query, source, "invalid query ordering".into());
            }
        }
    }
    Ok(())
}

fn required(
    declaration: &ParsedDeclaration,
    source: &str,
    fields: &[&str],
) -> Result<(), CompileError> {
    for field_name in fields {
        if !declaration.fields.contains_key(*field_name) {
            return failure(
                declaration,
                source,
                format!("`{}` requires field `{field_name}`", declaration.kind),
            );
        }
    }
    Ok(())
}

fn positive_query(declaration: &ParsedDeclaration) -> BTreeSet<String> {
    values(declaration, "all")
        .union(&values(declaration, "any"))
        .cloned()
        .collect()
}

fn values(declaration: &ParsedDeclaration, name: &str) -> BTreeSet<String> {
    list(field(declaration, name)).into_iter().collect()
}

fn field<'a>(declaration: &'a ParsedDeclaration, name: &str) -> Option<&'a str> {
    declaration
        .fields
        .get(name)
        .map(|value| value.trim().trim_matches('"'))
}

fn failure<T>(
    declaration: &ParsedDeclaration,
    source: &str,
    message: String,
) -> Result<T, CompileError> {
    Err(CompileError::new(
        message,
        source,
        declaration.location.offset,
    ))
}
