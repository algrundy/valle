//! Shared contracts and execution mechanisms for Virgil.
//!
//! This crate does not schedule work, expose an API, or implement a Vact
//! component. Those responsibilities belong to `virgild`, `vapi`, and the
//! external Vact repository respectively.

pub mod artifacts;
pub mod audit;
pub mod cache;
pub mod components;
pub mod context;
pub mod jobs;
pub mod objects;
pub mod plans;
pub mod policy;
pub mod runtime;
pub mod transport;

/// Constructs a typed deployment plan without hiding its architectural fields.
///
/// The macro is intentionally declarative rather than procedural: adding a
/// field to the plan model should still produce compiler errors at call sites.
#[macro_export]
macro_rules! deployment_plan {
    (
        schema_version: $schema_version:expr,
        subsystem: {
            id: $subsystem_id:expr,
            security: $security:expr,
            transport: $transport:expr,
            stages: [
                $(
                    {
                        id: $stage_id:expr,
                        component: $component:expr,
                        accepts: $accepts:expr,
                        emits: $emits:expr,
                        capabilities: $capabilities:expr,
                        limits: $limits:expr $(,)?
                    }
                ),+ $(,)?
            ],
            audit: $audit:expr $(,)?
        },
        worker: $worker:expr $(,)?
    ) => {{
        $crate::plans::DeploymentPlan {
            schema_version: $schema_version,
            subsystem: $crate::plans::SubsystemPlan {
                id: ($subsystem_id).into(),
                pipeline: $crate::plans::PipelinePlan {
                    stages: vec![
                        $(
                            $crate::plans::StagePlan {
                                id: ($stage_id).into(),
                                component: $component,
                                accepts: $accepts,
                                emits: $emits,
                                capabilities: $capabilities,
                                limits: $limits,
                            }
                        ),+
                    ],
                },
                security: $security,
                transport: $transport,
                audit: $audit,
            },
            worker: $worker,
        }
    }};
}
