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
