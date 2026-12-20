//! Windows paravirtualized clocks, interrupts and TLB flushes on compatible KVM hosts.
use super::*;

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Policy {
    #[default]
    Auto,
    Required,
    Off,
}

const FEATURES: [&str; 9] = [
    "base",
    "time",
    "vpindex",
    "synic",
    "synictimer",
    "frequencies",
    "runtime",
    "ipi",
    "tlbflush",
];

fn key(feature: &str) -> String {
    format!("hyperv.node.kubevirt.io/{feature}")
}

pub(super) fn supported(node: &Value) -> bool {
    let labels = &node["metadata"]["labels"];
    FEATURES.iter().all(|f| labels[key(f)] == "true")
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WindowsProfile {
    Standard,
    Optimized,
    Unavailable,
}

impl WindowsProfile {
    pub(super) fn check(self, os: Guest) -> Result<()> {
        if os == Guest::Windows && self == Self::Unavailable {
            return Err(unavailable(
                "No Ready KVM node with the required Windows timer and interrupt features",
            ));
        }
        Ok(())
    }
}

impl Policy {
    pub(super) fn resolve(self, nodes: &[Value]) -> WindowsProfile {
        if self == Self::Off {
            WindowsProfile::Standard
        } else if nodes.iter().any(supported) {
            WindowsProfile::Optimized
        } else if self == Self::Required {
            WindowsProfile::Unavailable
        } else {
            WindowsProfile::Standard
        }
    }
    pub(super) fn apply(self, plan: &mut Value, nodes: &[Value]) -> Result<()> {
        if self == Self::Off || plan["metadata"]["labels"]["kubevirt.io/os"] != "windows" {
            return Ok(());
        }
        let profile = self.resolve(nodes);
        profile.check(Guest::Windows)?;
        if profile != WindowsProfile::Optimized {
            return Ok(());
        }
        // Resolve all capabilities on one node and preserve them as scheduler
        // constraints. Do not pin a hostname or pool resources across nodes.
        let spec = &mut plan["spec"];
        for feature in FEATURES {
            spec["nodeSelector"][key(feature)] = json!("true");
        }
        let domain = &mut spec["domain"];
        domain["features"]["apic"] = json!({"enabled":true});
        domain["features"]["hyperv"] = json!({
            "relaxed":{"enabled":true},"vapic":{"enabled":true},
            "spinlocks":{"enabled":true,"spinlocks":8191},
            "vpindex":{"enabled":true},"synic":{"enabled":true},"synictimer":{"enabled":true},
            "frequencies":{"enabled":true},"runtime":{"enabled":true},
            "ipi":{"enabled":true},"tlbflush":{"enabled":true}
        });
        domain["clock"] = json!({"utc":{},"timer":{
            "hpet":{"present":false},"pit":{"tickPolicy":"delay"},
            "rtc":{"tickPolicy":"catchup"},"hyperv":{"present":true}
        }});
        Ok(())
    }
}

pub(super) fn admitted(plan: &Value, actual: &Value) -> bool {
    let expected = &plan["spec"];
    let spec = &actual["spec"];
    let hyperv = &expected["domain"]["features"]["hyperv"];
    if hyperv.is_null() {
        return true;
    }
    let hw = &spec["domain"];
    FEATURES
        .iter()
        .all(|f| spec["nodeSelector"][key(f)] == "true")
        && hw["features"]["apic"]["enabled"] == true
        && hyperv.as_object().is_some_and(|features| {
            features
                .keys()
                .all(|name| hw["features"]["hyperv"][name]["enabled"] == true)
        })
        && hw["features"]["hyperv"]["spinlocks"]["spinlocks"] == 8191
        && hw["clock"]["timer"]["hpet"]["present"] == false
        && hw["clock"]["timer"]["hyperv"]["present"] == true
        && hw["clock"]["timer"]["pit"]["tickPolicy"] == "delay"
        && hw["clock"]["timer"]["rtc"]["tickPolicy"] == "catchup"
}
