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

pub(crate) fn pod_affinity(image: &str, cpu_millis: u32, memory_mib: u32) -> Affinity {
    let now = chrono::Utc::now().timestamp();
    let mut preferred = preferences_at(Some(now));
    let greater = |key: &str, value: i64| NodeSelectorRequirement {
        key: key.into(),
        operator: "Gt".into(),
        values: Some(vec![value.to_string()]),
    };
    let mut add_hint = |weight, mut expressions: Vec<NodeSelectorRequirement>| {
        // No locality bonus on a full, unhealthy or stale node.
        expressions.push(NodeSelectorRequirement {
            key: "goldenhoop.dev.node-restriction.kubernetes.io/capacity".into(),
            operator: "In".into(),
            values: Some(vec!["high".into(), "medium".into(), "low".into()]),
        });
        expressions.push(greater(
            "goldenhoop.dev.node-restriction.kubernetes.io/capacity-until",
            now,
        ));
        preferred.push(PreferredSchedulingTerm {
            weight,
            preference: NodeSelectorTerm {
                match_expressions: Some(expressions),
                ..Default::default()
            },
        });
    };
    if let Some(key) = goldenhoop_protocol::placement::image_cache_key(image) {
        add_hint(25, vec![greater(&key, now)]);
    }
    add_hint(
        12,
        vec![
            greater(
                "goldenhoop.dev.node-restriction.kubernetes.io/numa-cpu",
                i64::from(cpu_millis) - 1,
            ),
            greater(
                "goldenhoop.dev.node-restriction.kubernetes.io/numa-memory",
                i64::from(memory_mib) - 1,
            ),
            greater(
                "goldenhoop.dev.node-restriction.kubernetes.io/numa-until",
                now,
            ),
        ],
    );
    Affinity {
        node_affinity: Some(NodeAffinity {
            preferred_during_scheduling_ignored_during_execution: Some(preferred),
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
        let required = Some(Affinity {
            node_affinity: Some(NodeAffinity {
                preferred_during_scheduling_ignored_during_execution: Some(preferences()),
                ..Default::default()
            }),
            ..Default::default()
        });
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

    #[test]
    fn locality_preferences_expire_and_cannot_override_required_nodes() {
        let image = format!("repo/agent@sha256:{}", "ab".repeat(32));
        let node = pod_affinity(&image, 1500, 512).node_affinity.unwrap();
        assert!(
            node.required_during_scheduling_ignored_during_execution
                .is_none()
        );
        let terms = node
            .preferred_during_scheduling_ignored_during_execution
            .unwrap();
        let image_terms = terms[3].preference.match_expressions.as_ref().unwrap();
        assert_eq!(
            image_terms[0].key,
            goldenhoop_protocol::placement::image_cache_key(&image).unwrap()
        );
        let numa = terms[4].preference.match_expressions.as_ref().unwrap();
        assert_eq!(numa[0].values.as_ref().unwrap()[0], "1499");
        assert_eq!(numa[1].values.as_ref().unwrap()[0], "511");
        assert_eq!(numa[2].values, image_terms[0].values);
        assert_eq!(image_terms[2].values, image_terms[0].values);
        assert_eq!(numa[4].values, numa[2].values);
    }
}
