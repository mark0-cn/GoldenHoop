//! Soft preferences never expand the required runtime or node pool.
use k8s_openapi::api::core::v1::{
    Affinity, NodeAffinity, NodeSelectorRequirement, NodeSelectorTerm, PreferredSchedulingTerm,
};

pub(crate) fn preferences() -> Vec<PreferredSchedulingTerm> {
    // Compare a numeric label to the Pod's admission time. A new Pod cannot
    // continue to prefer a node when its publisher has stopped refreshing.
    preferences_at(Some(chrono::Utc::now().timestamp()))
}

fn preferences_at(at: Option<i64>) -> Vec<PreferredSchedulingTerm> {
    [("high", 90), ("medium", 45), ("low", 10)]
        .into_iter()
        .map(|(tier, weight)| {
            let mut terms = vec![NodeSelectorRequirement {
                key: "goldenhoop.dev.node-restriction.kubernetes.io/capacity".into(),
                operator: "In".into(),
                values: Some(vec![tier.into()]),
            }];
            if let Some(at) = at {
                terms.push(NodeSelectorRequirement {
                    key: "goldenhoop.dev.node-restriction.kubernetes.io/capacity-until".into(),
                    operator: "Gt".into(),
                    values: Some(vec![at.to_string()]),
                });
            }
            PreferredSchedulingTerm {
                weight,
                preference: NodeSelectorTerm {
                    match_expressions: Some(terms),
                    ..Default::default()
                },
            }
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
    // Recreate the exact published soft preferences using the original
    // admission timestamp. Accept the two previous shapes on existing Pods.
    let mut expected = required.clone();
    let Some(node) = expected.as_mut().and_then(|a| a.node_affinity.as_mut()) else {
        return false;
    };
    let terms = actual
        .as_ref()
        .and_then(|a| a.node_affinity.as_ref())
        .and_then(|a| {
            a.preferred_during_scheduling_ignored_during_execution
                .as_ref()
        });
    let at = terms
        .and_then(|terms| terms.first())
        .and_then(|term| term.preference.match_expressions.as_ref())
        .and_then(|conditions| conditions.get(1))
        .and_then(|condition| condition.values.as_ref())
        .and_then(|values| values.first())
        .and_then(|raw| raw.parse::<i64>().ok())
        .filter(|v| *v > 0);
    node.preferred_during_scheduling_ignored_during_execution = terms.map(|_| preferences_at(at));
    *actual == expected
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_original_soft_timestamp_may_vary() {
        let required = Some(pod_affinity());
        for terms in [
            None,
            Some(preferences_at(None)),
            Some(preferences_at(Some(1000))),
        ] {
            let mut observed = required.clone();
            let node = observed.as_mut().unwrap().node_affinity.as_mut().unwrap();
            node.preferred_during_scheduling_ignored_during_execution = terms;
            assert!(matches_reservation(&observed, &required));
        }
        let mut observed = required.clone();
        observed
            .as_mut()
            .unwrap()
            .node_affinity
            .as_mut()
            .unwrap()
            .preferred_during_scheduling_ignored_during_execution
            .as_mut()
            .unwrap()[0]
            .weight = 70;
        assert!(!matches_reservation(&observed, &required));
    }
}
