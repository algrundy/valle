//! Whole-program checks that need to see every declaration at once, run
//! before lowering.
//!
//! Schema v3's validator did a lot more here — component existence,
//! read/write subset checks against declared components — because
//! "component" meant inline world-state data the same file also declared. In the
//! redefined language, a system's blueprints and facts are resolved
//! through VGate, not cross-checked against sibling declarations in this
//! file, so most of that no longer applies; per-field structural checks
//! (required fields present, correct shape) are handled by the lowering
//! functions in `compiler.rs`, which produce equally precise errors at the
//! point of use. What's left here is what genuinely needs whole-program
//! visibility: plane membership, duplicate declarations, and a world's
//! system bindings actually matching what's declared in the same file.
//!
//! Deeper semantic validation — component release resolution, port
//! contract compatibility, capability intersection, fact ownership, cycle
//! detection — is deliberately out of scope for this pass; the design
//! direction stages that as its own later step, once there's a component
//! registry (VGate) to resolve against.

use crate::{compiler::AuthorPlane, error::CompileError, parser::ParsedDeclaration, value::Value};
use std::collections::{BTreeMap, BTreeSet};

pub fn validate(
    declarations: &[ParsedDeclaration],
    source: &str,
    plane: AuthorPlane,
) -> Result<(), CompileError> {
    let allowed: &[&str] = match plane {
        AuthorPlane::System => &["component", "system", "world"],
        AuthorPlane::Client => &["query", "search", "facts"],
        AuthorPlane::Workspace => &[],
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

    if matches!(plane, AuthorPlane::System) {
        validate_world_system_versions(declarations, source)?;
    }
    Ok(())
}

/// A world's `systems: [name@version, ...]` must name systems actually
/// declared in this file, at the version it claims. This is the one check
/// that genuinely needs whole-program visibility rather than per-field
/// shape checking, so lowering can't do it on its own.
fn validate_world_system_versions(
    declarations: &[ParsedDeclaration],
    source: &str,
) -> Result<(), CompileError> {
    let mut system_versions: BTreeMap<&str, &str> = BTreeMap::new();
    for declaration in declarations.iter().filter(|d| d.kind == "system") {
        if let Some(Value::Ident(version)) = declaration.fields.get("version") {
            system_versions.insert(declaration.name.as_str(), version.as_str());
        }
        // A missing or malformed `version` is reported by `lower_picture`;
        // this pass only cross-checks versions that are actually present.
    }

    for world in declarations.iter().filter(|d| d.kind == "world") {
        let Some(Value::List(entries)) = world.fields.get("systems") else {
            continue;
        };
        for entry in entries {
            let Value::VersionedIdent { name, version } = entry else {
                // A bare identifier (missing `@version`) is a lowering-time
                // error (`lower_world` requires it), not this pass's job.
                continue;
            };
            match system_versions.get(name.as_str()) {
                None => {
                    return failure(
                        world,
                        source,
                        format!("world references unknown system `{name}`"),
                    );
                }
                Some(declared_version) if *declared_version != version => {
                    return failure(
                        world,
                        source,
                        format!("system `{name}` is not declared at version `{version}`"),
                    );
                }
                Some(_) => {}
            }
        }
    }
    Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::parse;

    #[test]
    fn rejects_declarations_outside_their_plane() {
        let source = "query q {\n    world: w\n}\n";
        let program = parse(source).unwrap();
        assert!(validate(&program.declarations, source, AuthorPlane::System).is_err());
    }

    #[test]
    fn rejects_duplicate_declarations() {
        let source = "system s {\n    version: 1.0.0\n}\nsystem s {\n    version: 1.0.0\n}\n";
        let program = parse(source).unwrap();
        assert!(validate(&program.declarations, source, AuthorPlane::System).is_err());
    }

    #[test]
    fn rejects_world_referencing_wrong_system_version() {
        let source = "system s {\n    version: 1.0.0\n}\nworld w {\n    version: 1.0.0\n    systems: [s@9.9.9]\n}\n";
        let program = parse(source).unwrap();
        assert!(validate(&program.declarations, source, AuthorPlane::System).is_err());
    }

    #[test]
    fn accepts_world_referencing_matching_system_version() {
        let source = "system s {\n    version: 1.0.0\n}\nworld w {\n    version: 1.0.0\n    systems: [s@1.0.0]\n}\n";
        let program = parse(source).unwrap();
        assert!(validate(&program.declarations, source, AuthorPlane::System).is_ok());
    }
}
