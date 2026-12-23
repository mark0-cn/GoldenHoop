//! Match packet source to the current KubeVirt Pod, VMI and driver receipt.
//! No identity or destination is accepted from an HTTP forwarding header.
use super::*;
use cluster::{INTENT, OWNER, PREFIX, check_label};
use std::net::Ipv4Addr;

fn peer(pod: &Value, ip: Ipv4Addr, app: &str, installation: Uuid) -> Result<(Uuid, Uuid, Uuid)> {
    let meta = &pod["metadata"];
    let labels = &meta["labels"];
    let id = |k: &str| {
        labels[k]
            .as_str()
            .and_then(|v| v.parse::<Uuid>().ok())
            .filter(|u| !u.is_nil() && labels[k] == u.to_string())
            .ok_or_else(missing)
    };
    let sid = id(OWNER)?;
    let vmi = id("kubevirt.io/created-by")?;
    if labels[web::WEB] != app
        || labels["kubevirt.io"] != "virt-launcher"
        || !check_label(pod, PREFIX, installation)
        || !meta["deletionTimestamp"].is_null()
        || pod["status"]["podIP"] != ip.to_string()
        || pod["status"]["phase"] != "Running"
        || pod["spec"]["hostNetwork"] == true
        || !meta["ownerReferences"].as_array().is_some_and(|rs| {
            rs.iter().any(|r| {
                r["kind"] == "VirtualMachineInstance"
                    && r["controller"] == true
                    && r["uid"] == vmi.to_string()
                    && r["name"] == name(sid)
            })
        })
    {
        return Err(missing());
    }
    Ok((sid, id(INTENT)?, vmi))
}
impl Registry {
    pub(in crate::qemu) fn match_desktop(&self, t: &desktop::Target) -> Result<()> {
        let receipt: Binding = read(&self.binding_path(t.sandbox))?;
        if receipt.id != t.sandbox
            || receipt.vmi != Some(t.vmi)
            || receipt.released
            || !receipt.provisioned
            || receipt.profile != CONSOLE
            || t.installation != self.cluster.config.installation
        {
            return Err(missing());
        }
        Ok(())
    }
    pub(in crate::qemu) async fn live_launcher(
        &self,
        h: &RuntimeHandle,
        node: &str,
    ) -> Result<desktop::Target> {
        let c = &self.cluster;
        let b: Binding = read(&self.binding_path(h.sandbox_id))?;
        if b.id != h.sandbox_id
            || b.profile != CONSOLE
            || h.profile != b.profile
            || b.intent.to_string() != h.backend_ref
            || b.released
            || !b.provisioned
        {
            return Err(missing());
        }
        c.namespace().await?;
        let vm = c.get(VMI, &name(b.id)).await?.ok_or_else(missing)?;
        let vmi = c.verify(&vm, &name(b.id), b.id, b.intent)?;
        if b.vmi != Some(vmi)
            || vm["status"]["phase"] != "Running"
            || vm["status"]["nodeName"] != node
            || !vm["metadata"]["deletionTimestamp"].is_null()
            || vm["status"]["migrationState"]["completed"] == false
        {
            return Err(conflict("The desktop moved or stopped"));
        }
        let pod = c.active_launcher(&vm).await?.ok_or_else(missing)?;
        if pod["metadata"]["namespace"] != c.config.namespace
            || pod["metadata"]["labels"]["kubevirt.io"] != "virt-launcher"
            || !check_label(&pod, PREFIX, c.config.installation)
            || !check_label(&pod, OWNER, b.id)
            || !check_label(&pod, INTENT, b.intent)
        {
            return Err(missing());
        }
        Ok(desktop::Target {
            installation: c.config.installation,
            sandbox: b.id,
            pod: uid(&pod)?,
            vmi,
        })
    }
    /// Resolve a network peer to (sandbox, workspace, driver intent). No Pod
    /// address is reused as a durable identity. Reject ambiguous or stale results.
    pub async fn web_peer(&self, ip: Ipv4Addr) -> Result<(Uuid, Uuid, Uuid)> {
        let c = &self.cluster;
        let provider = c.config.web.as_ref().ok_or_else(missing)?;
        let path = format!(
            "{}?fieldSelector=status.podIP%3D{}&labelSelector=goldenhoop.io%2Fvm-web%3D{}&limit=2",
            c.path("pods"),
            ip,
            provider.app
        );
        let resp = c
            .send(reqwest::Method::GET, &path, None)
            .await?
            .ok_or_else(missing)?;
        let [pod] = resp["items"].as_array().ok_or_else(missing)?.as_slice() else {
            return Err(missing());
        };
        if pod["metadata"]["namespace"] != c.config.namespace
            || resp["metadata"]["continue"]
                .as_str()
                .is_some_and(|v| !v.is_empty())
        {
            return Err(missing());
        }
        let (sid, intent, vmi) = peer(pod, ip, &provider.app, c.config.installation)?;
        let receipt: Binding = read(&self.binding_path(sid))?;
        if receipt.id != sid
            || receipt.intent != intent
            || receipt.vmi != Some(vmi)
            || receipt.profile != CONSOLE
            || !receipt.provisioned
            || receipt.released
        {
            return Err(missing());
        }
        let workspace = receipt.web_workspace.ok_or_else(missing)?;
        Ok((sid, workspace, intent))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn peer_requires_the_exact_pod_owner_and_source_address() {
        let [sid, owner, intent, vmi] = std::array::from_fn(|_| Uuid::new_v4());
        let ip = Ipv4Addr::new(10, 42, 0, 5);
        let pod = json!({"metadata":{"labels":{(web::WEB):"test-gh","kubevirt.io":"virt-launcher",(OWNER):sid,(PREFIX):owner,(INTENT):intent,"kubevirt.io/created-by":vmi},
    "ownerReferences":[{"kind":"VirtualMachineInstance","name":name(sid),"uid":vmi,"controller":true}]},"status":{"phase":"Running","podIP":ip}});
        assert_eq!(
            peer(&pod, ip, "test-gh", owner).unwrap(),
            (sid, intent, vmi)
        );
        assert!(peer(&pod, Ipv4Addr::LOCALHOST, "test-gh", owner).is_err());
        for (path, val) in [
            ("/metadata/deletionTimestamp", json!("now")),
            ("/metadata/ownerReferences/0/uid", json!(owner)),
            ("/metadata/labels/goldenhoop.io~1vm-web", json!("other")),
            ("/status/phase", json!("Pending")),
        ] {
            let mut altered = pod.clone();
            if path == "/metadata/deletionTimestamp" {
                altered["metadata"]["deletionTimestamp"] = val;
            } else {
                *altered.pointer_mut(path).unwrap() = val;
            }
            assert!(peer(&altered, ip, "test-gh", owner).is_err());
        }
    }
}
