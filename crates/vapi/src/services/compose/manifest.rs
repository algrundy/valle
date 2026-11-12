use std::{collections::BTreeMap, sync::Arc};

use valang::compile;
use valle_core::config_schema::ConfigurationSchema;

use crate::{
    catalog,
    proto::{Composition, CompositionPlan, Diagnostic, Severity},
    services::compose::{
        aux::{failed_plan, paths_of, summarize, symbol_anchor, units_of},
        lower::lower_with_components,
        validation::composition::validate_composition,
    },
    catalog::ComponentMap,
};

/// Compiled configuration schemas for the native services a composition
/// uses, keyed by service id. An `Err` explains why one is unavailable.
pub type NativeSchemas = BTreeMap<String, Result<Arc<ConfigurationSchema>, String>>;

/// Plans without any native-service schemas; a composition that installs a
/// native service is then not deployable.
#[cfg(test)]
pub fn resolve_with_components(
    composition: &Composition,
    components: &ComponentMap,
) -> CompositionPlan {
    resolve_with_schemas(composition, components, &NativeSchemas::new())
}

pub fn resolve_with_schemas(
    composition: &Composition,
    components: &ComponentMap,
    schemas: &NativeSchemas,
) -> CompositionPlan {
    let mut diagnostics = validate_composition(composition, components);

    let lowering = match lower_with_components(composition, components) {
        Ok(lowering) => lowering,
        Err(problem) => {
            if !diagnostics
                .iter()
                .any(|existing| existing.code == problem.code && existing.anchor == problem.anchor)
            {
                diagnostics.push(problem);
            }
            return failed_plan(diagnostics, components);
        }
    };

    let manifest = match compile(&lowering.source, catalog::compile_options()) {
        Ok(manifest) => manifest,
        Err(error) => {
            // A compile error here is our bug, not the person's: they drew a
            // shape, we produced the source. Say so plainly rather than
            // leaking a parser message onto a canvas that has no lines.
            diagnostics.push(Diagnostic {
                code: "lowering_failed".into(),
                message: "This system could not be prepared for deployment.".into(),
                severity: Severity::Error as i32,
                anchor: None,
                remedy: format!("Internal detail: {error}"),
            });
            return failed_plan(diagnostics, components);
        }
    };

    let world = manifest
        .worlds
        .iter()
        .find(|world| world.id == lowering.world_id);
    let Some(world) = world else {
        diagnostics.push(Diagnostic {
            code: "lowering_failed".into(),
            message: "This system could not be prepared for deployment.".into(),
            severity: Severity::Error as i32,
            anchor: None,
            remedy: "Internal detail: the lowered source declared no world.".into(),
        });
        return failed_plan(diagnostics, components);
    };

    let summary = summarize(&manifest, world, composition, &lowering, components);
    // Compile the actual runner plans too, not just the language manifest.
    // This planner is pure; these placeholders are never published or run.
    let planning = valled::proto::deploy::DeploymentConfig {
        worker_image: "valle/vworker:preview".into(),
        plan_bucket: "valle-plans".into(),
        minio_endpoint: String::new(),
        minio_region: String::new(),
        minio_access_key: String::new(),
        minio_secret_key: String::new(),
        minio_allow_http: false,
    };
    if let Err(error) = valled::deploy::planner::compile(&lowering.digest, &manifest, &planning) {
        diagnostics.push(Diagnostic {
            code: "invalid_runner_plan".into(),
            message: "This assembly cannot be deployed as worker/service runners.".into(),
            severity: Severity::Error as i32,
            anchor: None,
            remedy: error.to_string(),
        });
    }
    diagnostics.extend(native_schema_diagnostics(
        composition,
        components,
        &manifest,
        &lowering,
        schemas,
    ));
    let deployable = !diagnostics
        .iter()
        .any(|diagnostic| diagnostic.severity == Severity::Error as i32);

    CompositionPlan {
        deployable,
        diagnostics,
        composition_digest: lowering.digest.clone(),
        catalog_digest: catalog::digest_with_components(components),
        paths: paths_of(composition),
        units: units_of(composition, components),
        summary: Some(summary),
        world_id: lowering.world_id,
    }
}

/// Validates the `service.json` each native symbol would be deployed with
/// against the schema its descriptor pins: the same document and schema
/// Valled checks again before staging.
fn native_schema_diagnostics(
    composition: &Composition,
    components: &ComponentMap,
    manifest: &valang::ValangManifest,
    lowering: &crate::services::compose::proto::Lowering,
    schemas: &NativeSchemas,
) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    for symbol in &composition.symbols {
        let Some(release) = catalog::find(&symbol.catalog_ref, components) else {
            continue;
        };
        let Some(descriptor) = release.native() else {
            continue;
        };
        let Some(system) = lowering
            .system_of
            .get(&symbol.id)
            .and_then(|name| manifest.systems.iter().find(|system| &system.id == name))
        else {
            continue;
        };
        let anchor = Some(symbol_anchor(&symbol.id));
        let document = match valled::deploy::planner::native_service_configuration(
            uuid::Uuid::nil(),
            system,
            descriptor,
        ) {
            Ok(document) => document,
            Err(error) => {
                diagnostics.push(Diagnostic {
                    code: "invalid_setting".into(),
                    message: format!("“{}” cannot be configured: {error}", symbol.label),
                    severity: Severity::Error as i32,
                    anchor,
                    remedy: "Remove settings that the platform manages.".into(),
                });
                continue;
            }
        };
        let schema = match schemas.get(descriptor.service_id.as_str()) {
            Some(Ok(schema)) => schema,
            Some(Err(reason)) => {
                diagnostics.push(schema_unavailable(symbol, reason));
                continue;
            }
            None => {
                diagnostics.push(schema_unavailable(
                    symbol,
                    "no configuration schema was loaded for this service",
                ));
                continue;
            }
        };
        for violation in schema.violations(&document) {
            let setting = violation
                .instance_path
                .split('/')
                .nth(1)
                .unwrap_or_default()
                .replace("~1", "/")
                .replace("~0", "~");
            let field = release
                .catalog()
                .configuration
                .iter()
                .find(|field| field.name == setting);
            // A schema message can quote the offending value.
            let detail = if field.is_some_and(|field| field.sensitive) {
                "the value does not satisfy the service's schema".to_owned()
            } else {
                violation.message.clone()
            };
            diagnostics.push(Diagnostic {
                code: "schema_violation".into(),
                message: format!(
                    "“{}” setting `{}` is invalid: {detail}.",
                    symbol.label,
                    if violation.instance_path.is_empty() {
                        "/"
                    } else {
                        &violation.instance_path
                    }
                ),
                severity: Severity::Error as i32,
                anchor: match field {
                    Some(field) => Some(
                        crate::services::compose::validation::aux::setting_anchor(
                            symbol,
                            &field.name,
                        ),
                    ),
                    None => Some(symbol_anchor(&symbol.id)),
                },
                remedy: "Change the value to one the service's configuration schema accepts."
                    .into(),
            });
        }
    }
    diagnostics
}

fn schema_unavailable(symbol: &crate::proto::Symbol, reason: &str) -> Diagnostic {
    Diagnostic {
        code: "configuration_schema_unavailable".into(),
        message: format!(
            "“{}” cannot be checked against its configuration schema: {reason}.",
            symbol.label
        ),
        severity: Severity::Error as i32,
        anchor: Some(symbol_anchor(&symbol.id)),
        remedy: "Make the service's pinned schema readable to VAPI, then validate again.".into(),
    }
}

/// The fixture schemas behind `catalog::test_component_map`.
#[cfg(test)]
pub fn test_schemas() -> NativeSchemas {
    let descriptor = catalog::test_native_receiver();
    let schema = ConfigurationSchema::from_pinned_bytes(
        &descriptor.configuration_schema,
        &catalog::test_receiver_schema(),
    )
    .unwrap();
    NativeSchemas::from([(descriptor.service_id.as_str().to_owned(), Ok(Arc::new(schema)))])
}

#[cfg(test)]
pub fn resolve(composition: &Composition) -> CompositionPlan {
    resolve_with_schemas(composition, &catalog::test_component_map(), &test_schemas())
}
