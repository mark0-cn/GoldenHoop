//! Opt-in, display-only guest web access. A network-capable guest gets a
//! masqueraded NIC behind a default-deny launcher policy. Only the internal
//! web gateway is reachable. Admission refuses incomplete or drifted policies.
use super::*;
use reqwest::Method;
use std::net::Ipv4Addr;

pub(super) const WEB: &str = "goldenhoop.io/vm-web";
const APP: &str = "app.kubernetes.io/instance";
pub const DNS: u16 = 10553;
pub const HTTP: u16 = 10080;
pub const HTTPS: u16 = 10443;

#[derive(Clone)]
pub(super) struct Provider {
    pub(super) app: String,
    namespace: String,
}

fn invalid_config() -> ApiError {
    unavailable("Check the VM web Service and the dedicated launcher network policies")
}
fn deny_policy() -> Value {
    json!({"podSelector":{"matchLabels":{"kubevirt.io":"virt-launcher"}},"policyTypes":["Ingress","Egress"]})
}
impl Provider {
    pub(super) fn configured(guest_namespace: &str) -> Result<Option<Self>> {
        let Some(var) = std::env::var_os("GOLDENHOOP_QEMU_WEB") else {
            return Ok(None);
        };
        Self::parse(var.to_str().ok_or_else(invalid_config)?, guest_namespace).map(Some)
    }
    pub(super) fn parse(value: &str, guest_namespace: &str) -> Result<Self> {
        let (app, namespace) = value.split_once('.').ok_or_else(invalid_config)?;
        if !label(app)
            || !label(namespace)
            || !app.ends_with("-gh")
            || app.len() > 48
            || namespace == guest_namespace
            || guest_namespace == "default"
            || guest_namespace.starts_with("kube-")
        {
            return Err(invalid_config());
        }
        Ok(Self {
            app: app.to_owned(),
            namespace: namespace.to_owned(),
        })
    }
    fn service(&self) -> String {
        format!("{}-vm-web", self.app)
    }
    fn address(&self, svc: &Value) -> Result<Ipv4Addr> {
        let spec = &svc["spec"];
        let addr: Ipv4Addr = spec["clusterIP"]
            .as_str()
            .and_then(|s| s.parse().ok())
            .filter(Ipv4Addr::is_private)
            .ok_or_else(invalid_config)?;
        if svc["metadata"]["name"] != self.service()
            || svc["metadata"]["namespace"] != self.namespace
            || !svc["metadata"]["deletionTimestamp"].is_null()
            || spec["type"] != "ClusterIP"
            || spec["selector"] != json!({(APP):self.app})
            || spec["clusterIPs"] != json!([addr])
            || spec.get("externalIPs").is_some_and(|val| val != &json!([]))
            || !spec["ports"].as_array().is_some_and(|ports| {
                ports.len() == 4
                    && [
                        ("UDP", 53, DNS),
                        ("TCP", 53, DNS),
                        ("TCP", 80, HTTP),
                        ("TCP", 443, HTTPS),
                    ]
                    .iter()
                    .all(|(proto, port, to)| {
                        ports.iter().any(|p| {
                            p["protocol"] == *proto
                                && p["port"] == *port
                                && p["targetPort"] == *to
                                && p["nodePort"].is_null()
                        })
                    })
            })
        {
            return Err(invalid_config());
        }
        Ok(addr)
    }
    fn allow_policy(&self) -> Value {
        json!({
            "podSelector":{"matchLabels":{(WEB):self.app}},
            "policyTypes":["Ingress","Egress"],
            "egress":[{"to":[{"namespaceSelector":{"matchLabels":{"kubernetes.io/metadata.name":self.namespace}},
                            "podSelector":{"matchLabels":{(APP):self.app}}}],
                       "ports":[{"protocol":"UDP","port":DNS},{"protocol":"TCP","port":DNS},
                                {"protocol":"TCP","port":HTTP},{"protocol":"TCP","port":HTTPS}]}]
        })
    }
    fn verify_policies(&self, ns: &str, response: &Value) -> Result<()> {
        let mut deny = false;
        let mut allow = false;
        if response["metadata"]["continue"]
            .as_str()
            .is_some_and(|v| !v.is_empty())
        {
            return Err(invalid_config());
        }
        for item in response["items"].as_array().ok_or_else(invalid_config)? {
            let meta = &item["metadata"];
            if meta["namespace"] != ns || !meta["deletionTimestamp"].is_null() {
                return Err(invalid_config());
            }
            let spec = &item["spec"];
            if meta["name"] == format!("{}-deny", self.service()) && *spec == deny_policy() && !deny
            {
                deny = true;
            } else if meta["name"] == format!("{}-out", self.service())
                && *spec == self.allow_policy()
                && !allow
            {
                allow = true;
            } else if ["ingress", "egress"]
                .iter()
                .any(|k| !spec[*k].is_null() && spec[*k] != json!([]))
            {
                // Policies are additive. This dedicated namespace must have no other grants.
                return Err(invalid_config());
            }
        }
        if !deny || !allow {
            return Err(invalid_config());
        }
        Ok(())
    }
}
impl Registry {
    /// Whether the operator opted into controlled guest networking. This is
    /// not evidence of a running gateway. Use web_gateway before admission.
    pub fn web_configured(&self) -> bool {
        self.cluster.config.web.is_some()
    }

    /// Read the gateway Service and inspect both traffic directions before
    /// using its IPv4 address. Missing or expanded access fails closed.
    pub async fn web_gateway(&self) -> Result<Option<Ipv4Addr>> {
        let c = &self.cluster;
        let Some(web) = &c.config.web else {
            return Ok(None);
        };
        c.namespace().await?;
        let ns = &c.config.namespace;
        let np = format!("/apis/networking.k8s.io/v1/namespaces/{ns}/networkpolicies");
        let url = format!(
            "/api/v1/namespaces/{}/services/{}",
            web.namespace,
            web.service()
        );
        let (rules, service) = tokio::try_join!(
            c.send(Method::GET, &np, None),
            c.send(Method::GET, &url, None)
        )?;
        web.verify_policies(ns, &rules.ok_or_else(invalid_config)?)?;
        web.address(&service.ok_or_else(invalid_config)?).map(Some)
    }
}
pub(super) fn attach(plan: &mut Value, web: &Provider, ip: Ipv4Addr) {
    plan["metadata"]["labels"][WEB] = json!(web.app);
    let s = &mut plan["spec"];
    s["dnsPolicy"] = json!("None");
    s["dnsConfig"] = json!({"nameservers":[ip],"searches":["guest.invalid"]});
    s["networks"] = json!([{"name":"default","pod":{}}]);
    s["domain"]["devices"]["interfaces"] =
        json!([{"name":"default","model":"e1000","masquerade":{}}]);
}
fn absent(v: &Value) -> bool {
    v.is_null() || v == &json!([])
}
pub(super) fn admitted(plan: &Value, actual: &Value) -> bool {
    let exp = &plan["spec"];
    let s = &actual["spec"];
    let devices = &s["domain"]["devices"];
    if devices["autoattachPodInterface"] != false
        || plan["metadata"]["labels"][WEB] != actual["metadata"]["labels"][WEB]
    {
        return false;
    }
    if exp["networks"].is_null() {
        return absent(&s["networks"]) && absent(&devices["interfaces"]);
    }
    s["networks"] == exp["networks"]
        && s["dnsPolicy"] == exp["dnsPolicy"]
        && s["dnsConfig"] == exp["dnsConfig"]
        && devices["interfaces"] == exp["domain"]["devices"]["interfaces"]
}

#[cfg(test)]
mod tests {
    use super::*;
    fn provider() -> Provider {
        Provider::parse("workbench-gh.control", "guests").unwrap()
    }
    fn service() -> Value {
        json!({"metadata":{"name":"workbench-gh-vm-web","namespace":"control"},"spec":{
            "type":"ClusterIP","clusterIPs":["10.43.12.7"],"clusterIP":"10.43.12.7",
            "selector":{(APP):"workbench-gh"},
            "ports":[{"protocol":"TCP","port":443,"targetPort":HTTPS},
            {"protocol":"UDP","port":53,"targetPort":DNS},{"protocol":"TCP","port":53,"targetPort":DNS},
            {"protocol":"TCP","port":80,"targetPort":HTTP}]
        }})
    }
    #[test]
    fn service_must_be_a_dedicated_internal_ipv4_target() {
        let p = provider();
        assert_eq!(p.address(&service()).unwrap(), Ipv4Addr::new(10, 43, 12, 7));
        for (key, v) in [
            ("clusterIP", json!("1.1.1.1")),
            ("clusterIPs", json!(["10.43.12.7", "::1"])),
            ("externalIPs", json!(["1.1.1.1"])),
            ("ports", json!([])),
            ("selector", json!({})),
            ("type", json!("NodePort")),
        ] {
            let mut svc = service();
            svc["spec"][key] = v;
            assert!(p.address(&svc).is_err(), "{key}");
        }
        assert!(Provider::parse("workbench-gh.control", "control").is_err());
        assert!(Provider::parse("workbench-gh.control", "kube-system").is_err());
        assert!(Provider::parse("workbench-gh.bad/namespace", "guests").is_err());
    }
    #[test]
    fn network_boundaries_must_be_present_without_other_grants() {
        let p = provider();
        let policies = json!({"items":[{"metadata":{"name":"workbench-gh-vm-web-deny","namespace":"guests"},"spec":deny_policy()},
     {"metadata":{"name":"workbench-gh-vm-web-out","namespace":"guests"},"spec":p.allow_policy()},
     {"metadata":{"name":"gh-system-copy","namespace":"guests"},"spec":{"policyTypes":["Ingress","Egress"]}}]});
        p.verify_policies("guests", &policies).unwrap();
        for path in [
            "/items/0/spec/podSelector",
            "/items/1/spec/egress/0/to/0/namespaceSelector",
            "/items/1/spec/egress/0/ports",
        ] {
            let mut actual = policies.clone();
            *actual.pointer_mut(path).unwrap() = json!({});
            assert!(p.verify_policies("guests", &actual).is_err());
        }
        for key in ["egress", "ingress"] {
            let mut actual = policies.clone();
            actual["items"][2]["spec"][key] = json!([{}]);
            assert!(p.verify_policies("guests", &actual).is_err());
        }
        assert!(p.verify_policies("guests", &json!({"items":[]})).is_err());
    }
    #[test]
    fn nic_is_explicit_and_rejects_network_mutation() {
        let base = json!({"metadata":{"labels":{}},"spec":{"domain":{"devices":{"autoattachPodInterface":false}}}});
        let mut online = base.clone();
        attach(&mut online, &provider(), Ipv4Addr::new(10, 43, 0, 100));
        assert!(admitted(&base, &base));
        assert!(admitted(&online, &online));
        assert!(!admitted(&base, &online));
        assert!(!admitted(&online, &base));
        for path in [
            "/spec/domain/devices/interfaces/0/masquerade",
            "/spec/networks/0/pod",
            "/spec/dnsConfig/nameservers",
            "/spec/dnsPolicy",
            "/metadata/labels/goldenhoop.io~1vm-web",
        ] {
            let mut v = online.clone();
            *v.pointer_mut(path).unwrap() = Value::Null;
            assert!(!admitted(&online, &v));
        }
        let mut actual = online.clone();
        actual["spec"]["domain"]["devices"]["interfaces"][0]["bridge"] = json!({});
        assert!(!admitted(&online, &actual));
    }
}
