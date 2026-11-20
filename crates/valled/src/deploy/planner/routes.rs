//! Resolution of authored world routes into pinned, per-runner outbound
//! route plans.
//!
//! Two properties this module exists to hold:
//!
//! 1. Dispatch authority is *declared*, never inferred. A system that writes
//!    `document` and another that reads it are not connected until a `routes`
//!    entry says so. Incidental `reads`/`writes` overlap stays what it always
//!    was — composition input, not a delivery edge.
//! 2. An author never names transport. The target subject is derived here
//!    from this deployment's id and the resolved target runner, so a route
//!    cannot address anything outside its own deployment.
//!
//! This phase produces trusted metadata only. Nothing dispatches on it yet.

use std::collections::{BTreeMap, BTreeSet};

use uuid::Uuid;
use valang::{RouteDelivery as AuthoredDelivery, RouteManifest, SystemManifest, WorldManifest};
use valle_core::{
    components::ContractId,
    plans::{OutboundRoute, PageIndexOutput, ReplicaPolicy, RouteDelivery, TramPlan},
};

use crate::deploy::{names::runner_input_subject, planner::aux::runner_id};

/// Attaches every authored route to the runner hosting its source system.
///
/// Called after pooled systems have been grouped, so a route's endpoints
/// resolve to the runners that will actually be deployed — including the case
/// where source and target share one pooled runner — and before
/// `deployed_runner` serializes and hashes the plan.
pub fn attach(
    world: &WorldManifest,
    bound: &BTreeMap<&str, &SystemManifest>,
    deployment_id: Uuid,
    runners: &mut [(TramPlan, ReplicaPolicy)],
) -> anyhow::Result<()> {
    if world.routes.is_empty() {
        return Ok(());
    }

    let mut route_ids = BTreeSet::new();
    let mut identities = BTreeSet::new();
    let mut direct_edges = Vec::new();
    let mut attachments: Vec<(usize, OutboundRoute)> = Vec::new();

    for route in &world.routes {
        anyhow::ensure!(
            route_ids.insert(route.id.as_str()),
            "world `{}` declares duplicate route id `{}`",
            world.id,
            route.id
        );

        let source = endpoint(world, bound, route, &route.from, "source")?;
        let target = endpoint(world, bound, route, &route.to, "target")?;

        // The runtime routes on a bare contract name: `ContractId` cannot
        // carry an `@version` suffix, and a runner binding's `accepts`/`emits`
        // sets are built from names alone. Accepting a pinned version here
        // would silently drop it, so refuse instead of pretending.
        anyhow::ensure!(
            route.contract.version.is_none(),
            "route `{}` pins contract `{}@{}`, but routing distinguishes contracts by name \
             only; drop the version",
            route.id,
            route.contract.name,
            route.contract.version.as_deref().unwrap_or_default()
        );
        let contract_name = route.contract.name.as_str();
        let contract = ContractId::declared(contract_name)?;

        anyhow::ensure!(
            source
                .writes
                .iter()
                .any(|reference| reference.name == contract_name),
            "route `{}` carries `{contract_name}`, which source system `{}` does not write",
            route.id,
            route.from
        );
        anyhow::ensure!(
            source
                .writes
                .iter()
                .filter(|reference| reference.name == contract_name)
                .all(|reference| reference.version.is_none()),
            "route `{}` cannot use versioned `{contract_name}` writes from source system `{}`; \
             the runtime cannot distinguish contract versions",
            route.id,
            route.from
        );
        anyhow::ensure!(
            target
                .reads
                .iter()
                .any(|reference| reference.name == contract_name),
            "route `{}` carries `{contract_name}`, which target system `{}` does not read",
            route.id,
            route.to
        );
        anyhow::ensure!(
            target
                .reads
                .iter()
                .filter(|reference| reference.name == contract_name)
                .all(|reference| reference.version.is_none()),
            "route `{}` cannot use versioned `{contract_name}` reads from target system `{}`; \
             the runtime cannot distinguish contract versions",
            route.id,
            route.to
        );

        // Two routes with the same source, target, and contract are one edge
        // as far as the runtime can tell; keeping both would make the second
        // id meaningless and duplicate every delivery.
        anyhow::ensure!(
            identities.insert((route.from.as_str(), route.to.as_str(), contract_name)),
            "route `{}` duplicates the `{}` -> `{}` edge for contract `{contract_name}`; \
             the runtime cannot distinguish the two",
            route.id,
            route.from,
            route.to
        );

        let source_index = hosting_runner(runners, &route.from, route, "source")?;
        let target_index = hosting_runner(runners, &route.to, route, "target")?;

        anyhow::ensure!(
            runners[source_index].0.bindings[binding_index(&runners[source_index].0, &route.from)]
                .emits
                .contains(&contract),
            "route `{}` carries `{contract_name}`, which binding `{}` does not emit",
            route.id,
            route.from
        );
        anyhow::ensure!(
            runners[target_index].0.bindings[binding_index(&runners[target_index].0, &route.to)]
                .accepts
                .contains(&contract),
            "route `{}` carries `{contract_name}`, which binding `{}` does not accept",
            route.id,
            route.to
        );

        let delivery = match route.delivery {
            AuthoredDelivery::Direct => RouteDelivery::Direct,
            AuthoredDelivery::Dedupe => RouteDelivery::Dedupe,
        };
        if delivery == RouteDelivery::Direct {
            direct_edges.push((route.from.as_str(), route.to.as_str(), route.id.as_str()));
        }

        let target_runner = runner_id(target).to_owned();
        attachments.push((
            source_index,
            OutboundRoute {
                route_id: route.id.clone(),
                source_binding_id: route.from.clone(),
                contract,
                target_binding_id: route.to.clone(),
                target_subject: runner_input_subject(deployment_id, &target_runner),
                target_tram_id: target_runner,
                delivery,
                transform_id: route.transform.clone(),
            },
        ));
    }

    reject_direct_cycles(world, &direct_edges)?;

    for (index, route) in attachments {
        runners[index].0.routes.push(route);
    }
    for (plan, _) in runners.iter_mut() {
        // Grouping means one runner can collect routes from several systems;
        // ordering by id keeps the pinned plan (and its digest) independent
        // of the order systems were grouped in.
        plan.routes.sort_by(|left, right| {
            left.route_id
                .cmp(&right.route_id)
                .then_with(|| left.source_binding_id.cmp(&right.source_binding_id))
        });
    }
    Ok(())
}

/// Pins each `page-index` opt-in onto the runner hosting its producer.
///
/// The selection must name a system this world binds, and an output that
/// both the system and its deployed binding emit. Anything else fails the
/// plan, so a stale or mistyped selection never deploys as "indexing off".
pub fn attach_page_index(
    world: &WorldManifest,
    bound: &BTreeMap<&str, &SystemManifest>,
    runners: &mut [(TramPlan, ReplicaPolicy)],
) -> anyhow::Result<()> {
    for pin in &world.page_index {
        let system = bound.get(pin.from.as_str()).ok_or_else(|| {
            anyhow::anyhow!(
                "page-index selects `{}` from `{}`, which world `{}` does not bind",
                pin.contract,
                pin.from,
                world.id
            )
        })?;
        anyhow::ensure!(
            pin.contract == valle_core::workflow::PAGE_INDEX_CONTRACT,
            "page-index can only select `{}` outputs, not `{}`",
            valle_core::workflow::PAGE_INDEX_CONTRACT,
            pin.contract
        );
        anyhow::ensure!(
            system
                .writes
                .iter()
                .any(|reference| reference.name == pin.contract && reference.version.is_none()),
            "page-index selects `{}`, which system `{}` does not write",
            pin.contract,
            pin.from
        );
        let contract = ContractId::declared(&pin.contract)?;
        let index = runners
            .iter()
            .position(|(plan, _)| plan.bindings.iter().any(|binding| binding.id == pin.from))
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "page-index names system `{}`, which no runner hosts",
                    pin.from
                )
            })?;
        let plan = &mut runners[index].0;
        anyhow::ensure!(
            plan.bindings[binding_index(plan, &pin.from)]
                .emits
                .contains(&contract),
            "page-index selects `{}`, which binding `{}` does not emit",
            pin.contract,
            pin.from
        );
        plan.page_index.push(PageIndexOutput {
            binding_id: pin.from.clone(),
            contract,
        });
    }
    for (plan, _) in runners.iter_mut() {
        plan.page_index.sort();
        plan.page_index.dedup();
    }
    Ok(())
}

/// Resolves one route endpoint to a system this world actually binds.
/// A system that exists in the manifest but belongs to another world is not
/// reachable: a route never crosses a world boundary.
fn endpoint<'a>(
    world: &WorldManifest,
    bound: &BTreeMap<&str, &'a SystemManifest>,
    route: &RouteManifest,
    system_id: &str,
    role: &str,
) -> anyhow::Result<&'a SystemManifest> {
    bound.get(system_id).copied().ok_or_else(|| {
        anyhow::anyhow!(
            "route `{}` names {role} system `{system_id}`, which world `{}` does not bind",
            route.id,
            world.id
        )
    })
}

fn hosting_runner(
    runners: &[(TramPlan, ReplicaPolicy)],
    system_id: &str,
    route: &RouteManifest,
    role: &str,
) -> anyhow::Result<usize> {
    runners
        .iter()
        .position(|(plan, _)| plan.bindings.iter().any(|binding| binding.id == system_id))
        .ok_or_else(|| {
            anyhow::anyhow!(
                "route `{}` names {role} system `{system_id}`, which no runner hosts",
                route.id
            )
        })
}

fn binding_index(plan: &TramPlan, binding_id: &str) -> usize {
    plan.bindings
        .iter()
        .position(|binding| binding.id == binding_id)
        .expect("hosting_runner already established this runner hosts the binding")
}

/// Rejects any cycle formed entirely of `direct` routes.
///
/// A loop is only admissible when the author has said, somewhere in it, that
/// repeated identical work is absorbed — that is what `dedupe` declares. So
/// the cycle search runs over `direct` edges alone: a cycle that survives it
/// has no such guard anywhere and would run forever.
fn reject_direct_cycles(world: &WorldManifest, edges: &[(&str, &str, &str)]) -> anyhow::Result<()> {
    let mut adjacency: BTreeMap<&str, Vec<(&str, &str)>> = BTreeMap::new();
    for (from, to, route_id) in edges {
        adjacency.entry(from).or_default().push((to, route_id));
    }

    let mut settled = BTreeSet::new();
    let mut stack = Vec::new();
    let nodes: Vec<&str> = adjacency.keys().copied().collect();
    for node in nodes {
        visit(world, &adjacency, node, &mut settled, &mut stack)?;
    }
    Ok(())
}

fn visit<'a>(
    world: &WorldManifest,
    adjacency: &BTreeMap<&'a str, Vec<(&'a str, &'a str)>>,
    node: &'a str,
    settled: &mut BTreeSet<&'a str>,
    stack: &mut Vec<(&'a str, &'a str)>,
) -> anyhow::Result<()> {
    if settled.contains(node) {
        return Ok(());
    }
    for (next, route_id) in adjacency.get(node).map(Vec::as_slice).unwrap_or_default() {
        if let Some(start) = stack.iter().position(|(system, _)| system == next) {
            let mut path: Vec<String> = stack[start..]
                .iter()
                .map(|(system, route)| format!("{system} -({route})->"))
                .collect();
            path.push(format!("{node} -({route_id})-> {next}"));
            anyhow::bail!(
                "world `{}` declares a routing cycle of `direct` routes: {}; a cycle must \
                 contain an explicitly declared `dedupe` route",
                world.id,
                path.join(" ")
            );
        }
        stack.push((node, route_id));
        visit(world, adjacency, next, settled, stack)?;
        stack.pop();
    }
    settled.insert(node);
    Ok(())
}
