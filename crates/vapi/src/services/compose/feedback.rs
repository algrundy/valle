use std::collections::{BTreeMap, BTreeSet};

/// Select the links that close a cycle in drawing order. Excluding
/// these links gives the canvas and plan summary an acyclic layout skeleton;
/// the links themselves remain in the authored composition.
pub fn feedback_link_ids<'a>(edges: &[(&'a str, &'a str, &'a str)]) -> BTreeSet<&'a str> {
    let mut forward: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    let mut feedback = BTreeSet::new();

    for &(id, from, to) in edges {
        if from == to || can_reach(to, from, &forward) {
            feedback.insert(id);
        } else {
            forward.entry(from).or_default().push(to);
        }
    }
    feedback
}

fn can_reach(start: &str, target: &str, outgoing: &BTreeMap<&str, Vec<&str>>) -> bool {
    let mut pending = vec![start];
    let mut visited = BTreeSet::new();
    while let Some(node) = pending.pop() {
        if node == target {
            return true;
        }
        if !visited.insert(node) {
            continue;
        }
        pending.extend(outgoing.get(node).into_iter().flatten().copied());
    }
    false
}
