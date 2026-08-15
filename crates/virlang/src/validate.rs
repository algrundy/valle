use crate::{
    compiler::AuthorPlane, error::CompileError, manifest::ComponentType, parser::ParsedDeclaration,
};
use std::collections::{BTreeMap, BTreeSet};

pub fn validate(
    ds: &[ParsedDeclaration],
    source: &str,
    plane: AuthorPlane,
) -> Result<(), CompileError> {
    if plane == AuthorPlane::Workspace && !ds.is_empty() {
        return Err(CompileError::new(
            "component and subsystem declarations belong to the system plane",
            source,
            ds[0].location.offset,
        ));
    }
    let mut ids = BTreeSet::new();
    let mut components = BTreeMap::new();
    for d in ds {
        if d.kind != "component" && d.kind != "subsystem" {
            return Err(CompileError::new(
                format!(
                    "unknown declaration `{}`; Virlang supports only `component` and `subsystem`",
                    d.kind
                ),
                source,
                d.location.offset,
            ));
        }
        if !ids.insert(d.name.as_str()) {
            return Err(CompileError::new(
                format!("duplicate declaration `{}`", d.name),
                source,
                d.location.offset,
            ));
        }
        if d.kind == "component" {
            for f in ["version", "implements"] {
                if !d.fields.contains_key(f) {
                    return Err(CompileError::new(
                        format!("`component` requires field `{f}`"),
                        source,
                        d.location.offset,
                    ));
                }
            }
            let ty = match d.fields.get("type").map(String::as_str).unwrap_or("worker") {
                "worker" => ComponentType::Worker,
                "fact" => ComponentType::Fact,
                "authority" => ComponentType::Authority,
                "projection" => ComponentType::Projection,
                _ => continue,
            };
            if ty == ComponentType::Fact {
                for f in ["accepts", "emits", "reads", "writes"] {
                    if !d.fields.contains_key(f) {
                        return Err(CompileError::new(
                            format!(
                                "fact component requires `{f}` to make durability and provenance boundaries explicit"
                            ),
                            source,
                            d.location.offset,
                        ));
                    }
                }
            }
            components.insert(d.name.as_str(), (ty, d));
        }
    }
    for d in ds.iter().filter(|d| d.kind == "subsystem") {
        if !d.fields.contains_key("version") || !d.fields.contains_key("components") {
            return Err(CompileError::new(
                "`subsystem` requires `version` and `components`",
                source,
                d.location.offset,
            ));
        }
        for binding in parse_list(d.fields.get("components")) {
            let (path, version) = binding.rsplit_once('@').ok_or_else(|| {
                CompileError::new(
                    "component bindings require an explicit version",
                    source,
                    d.location.offset,
                )
            })?;
            let (folder, name) = path.split_once('/').ok_or_else(|| {
                CompileError::new(
                    "component bindings require `typed-folder/name@version`",
                    source,
                    d.location.offset,
                )
            })?;
            let Some((ty, decl)) = components.get(name) else {
                return Err(CompileError::new(
                    format!("subsystem references unknown component `{name}`"),
                    source,
                    d.location.offset,
                ));
            };
            if folder != ty.folder() {
                return Err(CompileError::new(
                    format!(
                        "component `{name}` has type `{}` and belongs in `{}/`",
                        ty.folder().trim_end_matches('s'),
                        ty.folder()
                    ),
                    source,
                    d.location.offset,
                ));
            }
            if decl.fields.get("version").map(String::as_str) != Some(version) {
                return Err(CompileError::new(
                    format!("component `{name}` is not declared at version `{version}`"),
                    source,
                    d.location.offset,
                ));
            }
        }
    }
    Ok(())
}
fn parse_list(v: Option<&String>) -> Vec<String> {
    v.map(String::as_str)
        .unwrap_or("")
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .split(',')
        .map(|x| x.trim().to_owned())
        .filter(|x| !x.is_empty())
        .collect()
}
