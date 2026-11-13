use std::collections::{BTreeMap, BTreeSet};
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::{
    audit::AuditPlan,
    components::{
        ComponentDescriptor, ComponentId, ComponentType, ComponentVersion, ContractId,
        HostCapability,
    },
    jobs::InvocationLimits,
    objects::validate_token,
    services::NativeServiceDescriptor,
    world::{ComponentQuery, SystemAccess},
};

/// One independently deployed subscription and its complete runtime authority.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TramPlan {
    pub schema_version: u32,
    pub system_id: String,
    pub tram_id: String,

    pub bindings: Vec<ComponentBinding>,

    /// System query/access contracts hosted by this runner. Empty for legacy
    /// component-invocation plans. The alias keeps existing MinIO plans valid.
    #[serde(default, alias = "ecs_systems")]
    pub systems: Vec<SystemExecutionPlan>,

    /// Outbound event routes this runner is authorized to dispatch on.
    /// Empty for every plan pinned before event-driven routing existed, and
    /// for any runner whose world declares no route out of its systems.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub routes: Vec<OutboundRoute>,

    /// Outputs of bindings on this runner that the world opted into
    /// workspace page indexing. Empty, and omitted, for every plan that
    /// predates the opt-in or does not select one: indexing is off by default.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub page_index: Vec<PageIndexOutput>,

    pub transport: TransportPlan,
    pub security: SecurityPlan,
    pub audit: AuditPlan,
    pub worker: WorkerPlan,
}

/// One pinned outbound route: where this runner's output for a given
/// contract is delivered, and under which delivery mode.
///
/// The target subject is derived by Valled from the deployment id and the
/// resolved target runner; it is pinned here so a message envelope can never
/// choose its own destination.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutboundRoute {
    /// The authored, world-unique route id.
    pub route_id: String,
    /// The binding on *this* runner whose output this route carries.
    pub source_binding_id: String,
    /// The contract carried, emitted by the source and accepted by the target.
    pub contract: ContractId,
    /// The binding that receives the message, on `target_tram_id`.
    pub target_binding_id: String,
    /// The runner hosting `target_binding_id`. May be this same runner when
    /// source and target share a pooled runner.
    pub target_tram_id: String,
    /// The target runner's deployment-scoped `.runs` subject.
    pub target_subject: String,
    pub delivery: RouteDelivery,
    /// The catalog definition a routed transform job runs. Never a revision:
    /// Valled pins the active revision when it admits each job.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transform_id: Option<String>,
}

/// One binding output pinned for workspace page indexing.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PageIndexOutput {
    pub binding_id: String,
    pub contract: ContractId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RouteDelivery {
    Direct,
    Dedupe,
}

impl OutboundRoute {
    fn validate(&self) -> anyhow::Result<()> {
        validate_token("route id", &self.route_id)?;
        validate_token("route source binding id", &self.source_binding_id)?;
        validate_token("route target binding id", &self.target_binding_id)?;
        validate_token("route target tram id", &self.target_tram_id)?;
        validate_token("route target subject", &self.target_subject)?;
        if let Some(transform_id) = &self.transform_id {
            crate::services::validate_transform_id(transform_id)?;
        }
        Ok(())
    }
}

/// The lifecycle lane selected for a pinned runner plan.
///
/// Systems and services intentionally share the same verified byte-artifact
/// and invocation contracts. The lane says whether those bindings are pooled
/// system work or one resident service; it does not weaken artifact
/// verification or introduce a native executable format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeLane {
    System,
    Service,
}

impl Default for RuntimeLane {
    fn default() -> Self {
        Self::System
    }
}

impl FromStr for RuntimeLane {
    type Err = anyhow::Error;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "system" => Ok(Self::System),
            "service" => Ok(Self::Service),
            other => {
                anyhow::bail!("unsupported runtime lane `{other}`; expected `system` or `service`")
            }
        }
    }
}

impl TramPlan {
    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.schema_version > 0,
            "tram plan schema version must be positive"
        );
        validate_token("system id", &self.system_id)?;
        validate_token("tram id", &self.tram_id)?;
        anyhow::ensure!(!self.bindings.is_empty(), "tram plan declares no bindings");

        let mut seen = BTreeSet::new();
        for binding in &self.bindings {
            binding.validate()?;
            anyhow::ensure!(
                seen.insert(binding.id.as_str()),
                "duplicate component binding id `{}`",
                binding.id
            );
        }
        let lane = self.runtime_lane()?;
        if lane == RuntimeLane::Service {
            anyhow::ensure!(
                self.bindings.len() == 1,
                "a service runner must contain exactly one service binding"
            );
            anyhow::ensure!(
                self.systems.is_empty(),
                "a service runner cannot declare system execution contracts"
            );
        }
        for system in &self.systems {
            system.validate()?;
            anyhow::ensure!(
                seen.contains(system.binding_id.as_str()),
                "system execution plan references an unknown runner binding `{}`",
                system.binding_id
            );
        }

        let mut route_ids = BTreeSet::new();
        for route in &self.routes {
            route.validate()?;
            anyhow::ensure!(
                route_ids.insert(route.route_id.as_str()),
                "duplicate outbound route id `{}`",
                route.route_id
            );
            // Dispatch authority is bounded by this runner: a route may only
            // name a binding this plan actually hosts, and only a contract
            // that binding is authorized to emit.
            let source = self.binding(&route.source_binding_id).map_err(|_| {
                anyhow::anyhow!(
                    "outbound route `{}` names binding `{}`, which this runner does not host",
                    route.route_id,
                    route.source_binding_id
                )
            })?;
            anyhow::ensure!(
                source.emits.contains(&route.contract),
                "outbound route `{}` carries contract `{}`, which binding `{}` does not emit",
                route.route_id,
                route.contract.as_str(),
                route.source_binding_id
            );
        }

        self.audit.validate()?;
        self.worker.validate()
    }

    /// Derives the runtime lane from the binding kinds so old serialized
    /// system plans remain valid without adding another required wire field.
    /// A runner may not mix resident services with pooled system bindings.
    pub fn runtime_lane(&self) -> anyhow::Result<RuntimeLane> {
        let contains_service = self
            .bindings
            .iter()
            .any(|binding| binding.component_type == ComponentType::Service);
        let contains_system = self
            .bindings
            .iter()
            .any(|binding| binding.component_type != ComponentType::Service);
        anyhow::ensure!(
            !(contains_service && contains_system),
            "runner plan mixes service and system bindings"
        );
        Ok(if contains_service {
            RuntimeLane::Service
        } else {
            RuntimeLane::System
        })
    }

    /// Looks up a binding by id within this pinned plan. This is the single
    /// place a worker (or the control plane, defense-in-depth) resolves the
    /// authority a `Job` is allowed to invoke against.
    pub fn binding(&self, binding_id: &str) -> anyhow::Result<&ComponentBinding> {
        self.bindings
            .iter()
            .find(|binding| binding.id == binding_id)
            .ok_or_else(|| anyhow::anyhow!("unknown component binding id `{binding_id}`"))
    }
}

/// Query and access authority attached to one runner binding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemExecutionPlan {
    pub binding_id: String,
    pub query: ComponentQuery,
    pub access: SystemAccess,
}

impl SystemExecutionPlan {
    fn validate(&self) -> anyhow::Result<()> {
        validate_token("system execution binding id", &self.binding_id)?;
        self.query.validate()?;
        self.access.validate_for(&self.query)
    }
}

/// Compatibility name for code compiled against the earlier ECS terminology.
#[deprecated(note = "use SystemExecutionPlan")]
pub type EcsSystemPlan = SystemExecutionPlan;

/// Preferred v3 name. `TramPlan` remains the serialized v2 name during the
/// rolling migration; domain trams live in `crate::world` and are never runners.
pub type SystemRunnerPlan = TramPlan;

/// What one component may be invoked as within a `TramPlan`,
/// what it may exchange, and the resource ceiling it may consume.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentBinding {
    pub id: String,
    pub component_type: ComponentType,

    pub component_id: ComponentId,
    pub version: Option<ComponentVersion>,

    /// Immutable, deployment-pinned configuration passed to every
    /// invocation of this binding. Jobs cannot add to or override this map.
    /// Values are strings because that is the Vact component-v1 wire shape;
    /// structured Valang values are encoded as compact JSON by Valled.
    #[serde(default)]
    pub configuration: BTreeMap<String, String>,

    pub accepts: BTreeSet<ContractId>,
    pub emits: BTreeSet<ContractId>,

    pub capabilities: BTreeSet<HostCapability>,
    pub limits: InvocationLimits,
}

impl ComponentBinding {
    fn validate(&self) -> anyhow::Result<()> {
        const MAXIMUM_CONFIGURATION_ENTRIES: usize = 128;
        const MAXIMUM_CONFIGURATION_KEY_BYTES: usize = 128;
        const MAXIMUM_CONFIGURATION_VALUE_BYTES: usize = 64 * 1024;
        const MAXIMUM_CONFIGURATION_BYTES: usize = 256 * 1024;

        validate_token("component binding id", &self.id)?;
        anyhow::ensure!(
            self.configuration.len() <= MAXIMUM_CONFIGURATION_ENTRIES,
            "component binding configuration has too many entries"
        );
        let mut configuration_bytes = 0usize;
        for (key, value) in &self.configuration {
            validate_token("component configuration key", key)?;
            anyhow::ensure!(
                key.len() <= MAXIMUM_CONFIGURATION_KEY_BYTES,
                "component configuration key `{key}` is too long"
            );
            anyhow::ensure!(
                value.len() <= MAXIMUM_CONFIGURATION_VALUE_BYTES,
                "component configuration value for `{key}` is too large"
            );
            anyhow::ensure!(
                !value.contains('\0'),
                "component configuration value for `{key}` contains a NUL byte"
            );
            configuration_bytes = configuration_bytes.saturating_add(key.len() + value.len());
        }
        anyhow::ensure!(
            configuration_bytes <= MAXIMUM_CONFIGURATION_BYTES,
            "component binding configuration is too large"
        );
        anyhow::ensure!(
            !self.accepts.is_empty(),
            "component binding accepts no contracts"
        );
        if self.component_type != ComponentType::Service {
            anyhow::ensure!(
                !self.emits.is_empty(),
                "component binding emits no contracts"
            );
        }
        self.limits.validate()
    }

    /// The tram binding is the sole authority over what a component may do.
    /// A descriptor's declared needs may only ever be validated against it,
    /// never expand it: component id/version must match, declared contracts
    /// and capabilities must be subsets, and any descriptor default limits
    /// may only tighten (never loosen) the binding's ceiling.
    ///
    /// Returns the effective invocation limits on success.
    pub fn authorize_descriptor(
        &self,
        descriptor: &ComponentDescriptor,
    ) -> anyhow::Result<InvocationLimits> {
        anyhow::ensure!(
            descriptor.component_id == self.component_id,
            "descriptor component id `{}` does not match tram binding `{}`",
            descriptor.component_id.as_str(),
            self.component_id.as_str()
        );
        if let Some(version) = &self.version {
            anyhow::ensure!(
                &descriptor.version == version,
                "descriptor version `{}` does not match tram binding version `{}`",
                descriptor.version.as_str(),
                version.as_str()
            );
        }
        anyhow::ensure!(
            descriptor.accepts.is_subset(&self.accepts),
            "descriptor accepts a contract not permitted by its tram binding"
        );
        anyhow::ensure!(
            descriptor.emits.is_subset(&self.emits),
            "descriptor emits a contract not permitted by its tram binding"
        );
        anyhow::ensure!(
            descriptor
                .required_capabilities
                .is_subset(&self.capabilities),
            "descriptor requires a capability not granted by its tram binding"
        );

        Ok(self.limits.effective(descriptor.default_limits.as_ref()))
    }

    /// Verifies that a native resident service is no broader than this
    /// deployment-pinned binding. Native service resource credentials are
    /// authorized separately by Valled's sealed-resource provider; this check
    /// binds the executable identity and its data contracts to the plan.
    pub fn authorize_native_service_descriptor(
        &self,
        descriptor: &NativeServiceDescriptor,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.component_type == ComponentType::Service,
            "native service descriptor was assigned to a non-service binding"
        );
        descriptor.validate()?;
        anyhow::ensure!(
            descriptor.service_id == self.component_id,
            "native service id `{}` does not match runner binding `{}`",
            descriptor.service_id.as_str(),
            self.component_id.as_str()
        );
        if let Some(version) = &self.version {
            anyhow::ensure!(
                &descriptor.version == version,
                "native service version `{}` does not match runner binding version `{}`",
                descriptor.version.as_str(),
                version.as_str()
            );
        }
        anyhow::ensure!(
            descriptor.accepts.is_subset(&self.accepts),
            "native service accepts a contract not permitted by its runner binding"
        );
        anyhow::ensure!(
            descriptor.emits.is_subset(&self.emits),
            "native service emits a contract not permitted by its runner binding"
        );
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkerPlan {
    pub artifact_cache_bytes: u64,
    pub compiled_cache_bytes: u64,
    pub maximum_concurrency: u32,
}

impl WorkerPlan {
    fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.artifact_cache_bytes > 0,
            "artifact cache must be positive"
        );
        anyhow::ensure!(
            self.compiled_cache_bytes > 0,
            "compiled cache must be positive"
        );
        anyhow::ensure!(
            self.maximum_concurrency > 0,
            "worker concurrency must be positive"
        );
        Ok(())
    }
}

/// User-authored runtime policy for a system: worker concurrency plus the
/// permitted replica range, kept separate from `WorkerPlan` (the wire value
/// consumed by `TramPlan`/vact) because this is the authoring-time contract
/// a planner validates and derives `WorkerPlan.maximum_concurrency` from,
/// not something a worker invocation ever sees directly.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimePolicy {
    pub concurrency: u32,
    pub replicas: ReplicaPolicy,
}

impl Default for RuntimePolicy {
    fn default() -> Self {
        Self {
            concurrency: 1,
            replicas: ReplicaPolicy::default(),
        }
    }
}

impl RuntimePolicy {
    pub fn validate(&self, lane: RuntimeLane) -> anyhow::Result<()> {
        anyhow::ensure!(self.concurrency > 0, "runtime concurrency must be positive");
        self.replicas.validate(lane)
    }
}

/// A baseline replica count plus how far it may elastically move, and
/// whether reaching zero is explicitly permitted. `baseline` is the normal
/// expected capacity, the candidate deployment's starting capacity, the
/// fallback when no workload history exists, and the center of the
/// user-authorized scaling band — never a statistical mean.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplicaPolicy {
    pub baseline: u32,
    pub elasticity: ReplicaElasticity,
    pub zero: ScaleToZeroPolicy,
}

impl Default for ReplicaPolicy {
    fn default() -> Self {
        Self {
            baseline: 1,
            elasticity: ReplicaElasticity::default(),
            zero: ScaleToZeroPolicy::default(),
        }
    }
}

impl ReplicaPolicy {
    /// `baseline - elasticity.down`, rejected (not clamped) if `down`
    /// exceeds `baseline`.
    pub fn minimum(&self) -> anyhow::Result<u32> {
        self.baseline
            .checked_sub(self.elasticity.down)
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "downward elasticity {} exceeds baseline {}",
                    self.elasticity.down,
                    self.baseline
                )
            })
    }

    /// `baseline + elasticity.up`, rejected (not clamped) on overflow.
    pub fn maximum(&self) -> anyhow::Result<u32> {
        self.baseline
            .checked_add(self.elasticity.up)
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "baseline {} plus upward elasticity {} overflows",
                    self.baseline,
                    self.elasticity.up
                )
            })
    }

    /// Whether `desired` falls within the derived `[minimum, maximum]` band.
    pub fn contains(&self, desired: u32) -> anyhow::Result<bool> {
        Ok(desired >= self.minimum()? && desired <= self.maximum()?)
    }

    /// `lane` is accepted for future lane-specific rules; today every rule
    /// here applies uniformly and a lane's distinct default (service lanes
    /// defaulting to scale-to-zero disallowed) is applied at construction
    /// time instead, not re-checked here.
    pub fn validate(&self, _lane: RuntimeLane) -> anyhow::Result<()> {
        anyhow::ensure!(self.baseline >= 1, "replica baseline must be at least one");
        self.minimum()?;
        self.maximum()?;

        let reaches_zero = self.elasticity.down == self.baseline;
        anyhow::ensure!(
            self.zero.allowed == reaches_zero,
            "zero.allowed must be {reaches_zero} because downward elasticity {} is{} equal to baseline {}",
            self.elasticity.down,
            if reaches_zero { "" } else { " not" },
            self.baseline
        );

        if self.zero.allowed {
            anyhow::ensure!(
                matches!(self.zero.after_idle_ms, Some(ms) if ms > 0),
                "zero.after-idle must be present and positive when zero is allowed"
            );
        } else {
            anyhow::ensure!(
                self.zero.after_idle_ms.is_none(),
                "zero.after-idle must be absent when zero is not allowed"
            );
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplicaElasticity {
    pub down: u32,
    pub up: u32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScaleToZeroPolicy {
    pub allowed: bool,
    pub after_idle_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecurityPlan {
    pub scope: ScopePolicy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScopePolicy {
    PublicOnly,
    TenantOnly,
    PublicOrTenant,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransportPlan {
    pub input: InputTransport,
    pub output: OutputTransport,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum InputTransport {
    Local,
    Nats { subject: String, consumer: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OutputTransport {
    Stdout,
    Nats { subject: String },
}
