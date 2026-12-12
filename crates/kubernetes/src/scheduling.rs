//! Soft preferences never expand the required runtime or node pool.
use k8s_openapi::api::core::v1::{
    Affinity, NodeAffinity, NodeSelectorRequirement, NodeSelectorTerm, PreferredSchedulingTerm,
};

pub(crate) fn preferences() -> Vec<PreferredSchedulingTerm> {
    [("high", 90), ("medium", 45), ("low", 10)]
        .into_iter()
        .map(|(tier, weight)| PreferredSchedulingTerm {
            weight,
            preference: NodeSelectorTerm {
                match_expressions: Some(vec![NodeSelectorRequirement {
                    key: "goldenhoop.dev.node-restriction.kubernetes.io/capacity".into(),
                    operator: "In".into(),
                    values: Some(vec![tier.into()]),
                }]),
                ..Default::default()
            },
        })
        .collect()
}

pub(crate) fn pod_affinity() -> Affinity {
    Affinity {
        node_affinity: Some(NodeAffinity {
            preferred_during_scheduling_ignored_during_execution: Some(preferences()),
            ..Default::default()
        }),
        ..Default::default()
    }
}

pub(crate) fn matches_reservation(actual: &Option<Affinity>, required: &Option<Affinity>) -> bool {
    if actual == required {
        return true;
    }
    // Reservations made before tiered scheduling had no preferences. All
    // hard constraints and any other affinity terms must still match exactly.
    let mut prior = required.clone();
    if let Some(node) = prior.as_mut().and_then(|a| a.node_affinity.as_mut()) {
        node.preferred_during_scheduling_ignored_during_execution = None;
    }
    *actual == prior
}
