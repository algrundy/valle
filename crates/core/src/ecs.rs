//! World-state contracts shared by Valang, the control plane, workers, and API.
//!
//! A tram is deliberately only an identity. Components are inert versioned
//! data, and systems are the only executable behavior. Systems never mutate a
//! world directly: they return a command buffer which is validated and applied
//! atomically by the world owner.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::objects::validate_token;

/// Vact input contract used when a system processes a host-selected world
/// snapshot. The generic `Job` carries the object reference and release.
pub const SYSTEM_INPUT_CONTRACT: &str = "valle.ecs.system-input.v1";

/// Vact output contract containing mutations proposed by a world system.
pub const COMMAND_BUFFER_CONTRACT: &str = "valle.ecs.command-buffer.v1";

// The contract identifiers remain unchanged on the wire. These aliases keep
// source compatibility while new code uses the domain language.
#[deprecated(note = "use SYSTEM_INPUT_CONTRACT")]
pub const ECS_SYSTEM_INPUT_CONTRACT: &str = SYSTEM_INPUT_CONTRACT;

#[deprecated(note = "use COMMAND_BUFFER_CONTRACT")]
pub const ECS_COMMAND_BUFFER_CONTRACT: &str = COMMAND_BUFFER_CONTRACT;

macro_rules! world_id {
    ($name:ident, $label:literal) => {
        #[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(try_from = "String")]
        pub struct $name(String);

        impl $name {
            pub fn declared(value: impl Into<String>) -> anyhow::Result<Self> {
                let value = value.into();
                validate_token($label, &value)?;
                Ok(Self(value))
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<String> for $name {
            type Error = String;

            fn try_from(value: String) -> Result<Self, Self::Error> {
                Self::declared(value).map_err(|error| error.to_string())
            }
        }
    };
}

world_id!(WorldId, "world id");
world_id!(TramId, "tram id");
world_id!(ComponentTypeId, "component type id");
world_id!(SystemId, "system id");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComponentStorage {
    /// Frequently queried state owned by the world store.
    Hot,
    /// Durable state that may be queried less frequently.
    Durable,
    /// A small component record containing a reference to immutable blob data.
    BlobReference,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentSchema {
    pub id: ComponentTypeId,
    pub version: u32,
    pub contract: String,
    pub storage: ComponentStorage,
}

impl ComponentSchema {
    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.version > 0,
            "component schema version must be positive"
        );
        validate_token("component schema contract", &self.contract)
    }
}

/// Composition query evaluated by the world owner. `changed` narrows matches
/// to trams whose named components changed after a supplied world revision.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentQuery {
    pub all: BTreeSet<ComponentTypeId>,
    pub any: BTreeSet<ComponentTypeId>,
    pub none: BTreeSet<ComponentTypeId>,
    pub changed: BTreeSet<ComponentTypeId>,
}

impl ComponentQuery {
    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            !self.all.is_empty() || !self.any.is_empty(),
            "component query must require at least one component"
        );
        anyhow::ensure!(
            self.all.is_disjoint(&self.none) && self.any.is_disjoint(&self.none),
            "component query both includes and excludes the same component"
        );
        let positive = self.all.union(&self.any).cloned().collect::<BTreeSet<_>>();
        anyhow::ensure!(
            self.changed.is_subset(&positive),
            "changed components must also be required by the query"
        );
        Ok(())
    }

    fn matches(&self, components: &BTreeMap<ComponentTypeId, StoredComponent>, after: u64) -> bool {
        self.all.iter().all(|id| components.contains_key(id))
            && (self.any.is_empty() || self.any.iter().any(|id| components.contains_key(id)))
            && self.none.iter().all(|id| !components.contains_key(id))
            && self.changed.iter().all(|id| {
                components
                    .get(id)
                    .is_some_and(|value| value.revision > after)
            })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemAccess {
    pub reads: BTreeSet<ComponentTypeId>,
    pub writes: BTreeSet<ComponentTypeId>,
}

impl SystemAccess {
    pub fn validate_for(&self, query: &ComponentQuery) -> anyhow::Result<()> {
        let accessible = self
            .reads
            .union(&self.writes)
            .cloned()
            .collect::<BTreeSet<_>>();
        anyhow::ensure!(
            query.all.is_subset(&accessible)
                && query.any.is_subset(&accessible)
                && query.changed.is_subset(&accessible),
            "system query accesses an undeclared component"
        );
        anyhow::ensure!(
            !self.writes.is_empty(),
            "system declares no component writes"
        );
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemContract {
    pub id: SystemId,
    pub version: String,
    pub implementation: String,
    pub query: ComponentQuery,
    pub access: SystemAccess,
}

impl SystemContract {
    pub fn validate(&self) -> anyhow::Result<()> {
        validate_token("system version", &self.version)?;
        anyhow::ensure!(
            !self.implementation.trim().is_empty(),
            "system implementation is empty"
        );
        self.query.validate()?;
        self.access.validate_for(&self.query)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredComponent {
    pub schema_version: u32,
    pub media_type: String,
    pub bytes: Vec<u8>,
    pub revision: u64,
}

impl StoredComponent {
    pub fn new(
        schema_version: u32,
        media_type: impl Into<String>,
        bytes: Vec<u8>,
    ) -> anyhow::Result<Self> {
        anyhow::ensure!(
            schema_version > 0,
            "component schema version must be positive"
        );
        let media_type = media_type.into();
        anyhow::ensure!(
            !media_type.trim().is_empty(),
            "component media type is empty"
        );
        Ok(Self {
            schema_version,
            media_type,
            bytes,
            revision: 0,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TramSnapshot {
    pub tram_id: TramId,
    pub generation: u64,
    pub components: BTreeMap<ComponentTypeId, StoredComponent>,
}

/// Typed contents of the input object referenced by a normal Vact `Job`.
/// Queries remain with the world owner; the WASM guest receives only matches.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemInput {
    pub schema_version: u32,
    pub world_id: WorldId,
    pub system_id: SystemId,
    pub input_revision: u64,
    pub changed_after: u64,
    pub trams: Vec<TramSnapshot>,
}

impl SystemInput {
    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.schema_version > 0,
            "system input schema version must be positive"
        );
        anyhow::ensure!(
            self.changed_after <= self.input_revision,
            "change cursor is ahead of input revision"
        );
        anyhow::ensure!(!self.trams.is_empty(), "system input contains no trams");

        let mut seen = BTreeSet::new();
        for tram in &self.trams {
            anyhow::ensure!(tram.generation > 0, "tram generation must be positive");
            anyhow::ensure!(
                seen.insert(&tram.tram_id),
                "system input contains a duplicate tram"
            );
            anyhow::ensure!(
                tram.components
                    .values()
                    .all(|component| component.revision <= self.input_revision),
                "system input contains a component newer than its world revision"
            );
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum WorldCommand {
    Spawn {
        tram_id: TramId,
    },
    Despawn {
        tram_id: TramId,
        generation: u64,
    },
    SetComponent {
        tram_id: TramId,
        generation: u64,
        component_type: ComponentTypeId,
        value: StoredComponent,
    },
    RemoveComponent {
        tram_id: TramId,
        generation: u64,
        component_type: ComponentTypeId,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandBuffer {
    pub schema_version: u32,
    pub world_id: WorldId,
    pub system_id: SystemId,
    pub input_revision: u64,
    pub idempotency_key: String,
    pub commands: Vec<WorldCommand>,
}

impl CommandBuffer {
    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.schema_version > 0,
            "command buffer schema version must be positive"
        );
        validate_token("command buffer idempotency key", &self.idempotency_key)?;
        anyhow::ensure!(
            !self.commands.is_empty(),
            "command buffer contains no commands"
        );
        Ok(())
    }
}

#[derive(Debug, Clone)]
struct TramState {
    generation: u64,
    components: BTreeMap<ComponentTypeId, StoredComponent>,
}

/// Reference world implementation used by local execution and contract tests.
/// Production stores can implement the same revision and command semantics.
#[derive(Debug, Clone)]
pub struct WorldState {
    id: WorldId,
    revision: u64,
    trams: BTreeMap<TramId, TramState>,
    applied: BTreeSet<String>,
}

impl WorldState {
    pub fn new(id: WorldId) -> Self {
        Self {
            id,
            revision: 0,
            trams: BTreeMap::new(),
            applied: BTreeSet::new(),
        }
    }

    pub fn id(&self) -> &WorldId {
        &self.id
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn query(
        &self,
        query: &ComponentQuery,
        changed_after: u64,
    ) -> anyhow::Result<Vec<TramSnapshot>> {
        query.validate()?;
        anyhow::ensure!(
            changed_after <= self.revision,
            "query revision is ahead of the world"
        );
        Ok(self
            .trams
            .iter()
            .filter(|(_, tram)| query.matches(&tram.components, changed_after))
            .map(|(tram_id, tram)| TramSnapshot {
                tram_id: tram_id.clone(),
                generation: tram.generation,
                components: tram.components.clone(),
            })
            .collect())
    }

    /// Applies all commands or none. Replaying an already committed
    /// idempotency key is a successful no-op and returns the committed revision.
    pub fn apply(
        &mut self,
        system: &SystemContract,
        buffer: &CommandBuffer,
    ) -> anyhow::Result<u64> {
        system.validate()?;
        buffer.validate()?;
        anyhow::ensure!(
            buffer.world_id == self.id,
            "command buffer targets another world"
        );
        anyhow::ensure!(
            buffer.system_id == system.id,
            "command buffer names another system"
        );
        if self.applied.contains(&buffer.idempotency_key) {
            return Ok(self.revision);
        }
        anyhow::ensure!(
            buffer.input_revision == self.revision,
            "command buffer was produced from a stale world revision"
        );

        let next_revision = self.revision.saturating_add(1);
        let mut next = self.trams.clone();
        for command in &buffer.commands {
            match command {
                WorldCommand::Spawn { tram_id } => {
                    anyhow::ensure!(!next.contains_key(tram_id), "tram already exists");
                    next.insert(
                        tram_id.clone(),
                        TramState {
                            generation: 1,
                            components: BTreeMap::new(),
                        },
                    );
                }
                WorldCommand::Despawn {
                    tram_id,
                    generation,
                } => {
                    require_generation(&next, tram_id, *generation)?;
                    next.remove(tram_id);
                }
                WorldCommand::SetComponent {
                    tram_id,
                    generation,
                    component_type,
                    value,
                } => {
                    anyhow::ensure!(
                        system.access.writes.contains(component_type),
                        "system attempted an undeclared component write"
                    );
                    anyhow::ensure!(
                        value.schema_version > 0,
                        "component schema version must be positive"
                    );
                    let tram = require_generation_mut(&mut next, tram_id, *generation)?;
                    let mut value = value.clone();
                    value.revision = next_revision;
                    tram.components.insert(component_type.clone(), value);
                }
                WorldCommand::RemoveComponent {
                    tram_id,
                    generation,
                    component_type,
                } => {
                    anyhow::ensure!(
                        system.access.writes.contains(component_type),
                        "system attempted an undeclared component write"
                    );
                    let tram = require_generation_mut(&mut next, tram_id, *generation)?;
                    tram.components.remove(component_type);
                }
            }
        }

        self.trams = next;
        self.revision = next_revision;
        self.applied.insert(buffer.idempotency_key.clone());
        Ok(self.revision)
    }
}

/// Compatibility name for the earlier implementation terminology.
#[deprecated(note = "use WorldState")]
pub type EcsWorld = WorldState;

fn require_generation<'a>(
    trams: &'a BTreeMap<TramId, TramState>,
    tram_id: &TramId,
    generation: u64,
) -> anyhow::Result<&'a TramState> {
    let tram = trams
        .get(tram_id)
        .ok_or_else(|| anyhow::anyhow!("tram does not exist"))?;
    anyhow::ensure!(
        tram.generation == generation,
        "tram generation does not match"
    );
    Ok(tram)
}

fn require_generation_mut<'a>(
    trams: &'a mut BTreeMap<TramId, TramState>,
    tram_id: &TramId,
    generation: u64,
) -> anyhow::Result<&'a mut TramState> {
    let tram = trams
        .get_mut(tram_id)
        .ok_or_else(|| anyhow::anyhow!("tram does not exist"))?;
    anyhow::ensure!(
        tram.generation == generation,
        "tram generation does not match"
    );
    Ok(tram)
}
