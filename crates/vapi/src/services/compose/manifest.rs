use valang::compile;

use crate::{
    catalog,
    proto::{Composition, CompositionPlan, Diagnostic, Severity},
    services::compose::{
        aux::{failed_plan, paths_of, summarize, units_of},
        lower::lower,
        validation::composition::validate_composition,
    },
};

pub fn resolve(composition: &Composition) -> CompositionPlan {
    let mut diagnostics = validate_composition(composition);

    let lowering = match lower(composition) {
        Ok(lowering) => lowering,
        Err(problem) => {
            diagnostics.push(problem);
            return failed_plan(diagnostics);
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
            return failed_plan(diagnostics);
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
        return failed_plan(diagnostics);
    };

    let summary = summarize(&manifest, world, composition, &lowering);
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
    let deployable = !diagnostics
        .iter()
        .any(|diagnostic| diagnostic.severity == Severity::Error as i32);

    CompositionPlan {
        deployable,
        diagnostics,
        composition_digest: lowering.digest.clone(),
        catalog_digest: catalog::digest(),
        paths: paths_of(composition),
        units: units_of(composition),
        summary: Some(summary),
    }
}
