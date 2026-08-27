use std::collections::BTreeSet;

use core::ecs::{
    CommandBuffer, ComponentQuery, ComponentTypeId, EcsWorld, StoredComponent, SystemAccess,
    SystemContract, SystemId, TramId, WorldCommand, WorldId,
};
use core::{context::ExecutionContext, jobs::SystemRunJob};

fn id(value: &str) -> ComponentTypeId {
    ComponentTypeId::declared(value).unwrap()
}

fn movement_system() -> SystemContract {
    SystemContract {
        id: SystemId::declared("advance").unwrap(),
        version: "1.0.0".into(),
        implementation: "valle:advance@1.0.0".into(),
        query: ComponentQuery {
            all: BTreeSet::from([id("position"), id("velocity")]),
            changed: BTreeSet::from([id("velocity")]),
            ..Default::default()
        },
        access: SystemAccess {
            reads: BTreeSet::from([id("position"), id("velocity")]),
            writes: BTreeSet::from([id("position"), id("velocity")]),
        },
    }
}

fn value(bytes: &[u8]) -> StoredComponent {
    StoredComponent::new(1, "application/json", bytes.to_vec()).unwrap()
}

#[test]
fn query_matches_composition_and_changed_revision() -> anyhow::Result<()> {
    let system = movement_system();
    let world_id = WorldId::declared("fleet")?;
    let tram_id = TramId::declared("tram-42")?;
    let mut world = EcsWorld::new(world_id.clone());
    world.apply(
        &system,
        &CommandBuffer {
            schema_version: 1,
            world_id: world_id.clone(),
            system_id: system.id.clone(),
            input_revision: 0,
            idempotency_key: "seed-1".into(),
            commands: vec![WorldCommand::Spawn {
                tram_id: tram_id.clone(),
            }],
        },
    )?;
    world.apply(
        &system,
        &CommandBuffer {
            schema_version: 1,
            world_id,
            system_id: system.id.clone(),
            input_revision: 1,
            idempotency_key: "seed-2".into(),
            commands: vec![
                WorldCommand::SetComponent {
                    tram_id: tram_id.clone(),
                    generation: 1,
                    component_type: id("position"),
                    value: value(br#"{"x":0}"#),
                },
                WorldCommand::SetComponent {
                    tram_id,
                    generation: 1,
                    component_type: id("velocity"),
                    value: value(br#"{"x":1}"#),
                },
            ],
        },
    )?;

    assert_eq!(world.query(&system.query, 0)?.len(), 1);
    assert_eq!(world.query(&system.query, 2)?.len(), 0);
    Ok(())
}

#[test]
fn command_buffers_are_atomic_authorized_and_idempotent() -> anyhow::Result<()> {
    let system = movement_system();
    let world_id = WorldId::declared("fleet")?;
    let tram_id = TramId::declared("tram-7")?;
    let mut world = EcsWorld::new(world_id.clone());
    let spawn = CommandBuffer {
        schema_version: 1,
        world_id: world_id.clone(),
        system_id: system.id.clone(),
        input_revision: 0,
        idempotency_key: "spawn-7".into(),
        commands: vec![WorldCommand::Spawn {
            tram_id: tram_id.clone(),
        }],
    };
    assert_eq!(world.apply(&system, &spawn)?, 1);
    assert_eq!(world.apply(&system, &spawn)?, 1);

    let denied = CommandBuffer {
        schema_version: 1,
        world_id,
        system_id: system.id.clone(),
        input_revision: 1,
        idempotency_key: "bad-write".into(),
        commands: vec![WorldCommand::SetComponent {
            tram_id,
            generation: 1,
            component_type: id("secret"),
            value: value(b"hidden"),
        }],
    };
    assert!(world.apply(&system, &denied).is_err());
    assert_eq!(world.revision(), 1);
    Ok(())
}

#[test]
fn distributed_system_run_carries_snapshots_not_query_ast() -> anyhow::Result<()> {
    let system = movement_system();
    let world_id = WorldId::declared("fleet")?;
    let tram_id = TramId::declared("tram-9")?;
    let mut world = EcsWorld::new(world_id.clone());
    world.apply(
        &system,
        &CommandBuffer {
            schema_version: 1,
            world_id: world_id.clone(),
            system_id: system.id.clone(),
            input_revision: 0,
            idempotency_key: "spawn-9".into(),
            commands: vec![WorldCommand::Spawn { tram_id }],
        },
    )?;
    let snapshots = vec![core::ecs::TramSnapshot {
        tram_id: TramId::declared("tram-9")?,
        generation: 1,
        components: Default::default(),
    }];
    let run = SystemRunJob {
        schema_version: 1,
        id: "run-9".into(),
        idempotency_key: "run-9-at-1".into(),
        execution: ExecutionContext::public("execution-9", "trace-9"),
        world_id,
        system_id: system.id,
        runner_id: "realtime".into(),
        input_revision: world.revision(),
        changed_after: 0,
        trams: snapshots,
        attempt: 0,
    };
    run.validate()
}
