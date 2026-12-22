//! Namespaced Kubernetes operations. Only server-generated names and immutable
//! UIDs are used for deletion. Read errors are not proof of disappearance.
use super::*;
use reqwest::{Method, StatusCode};
use tokio::time::{Instant, sleep};

pub(super) const VMI: &str = "virtualmachineinstances";
pub(super) const GUEST_SHUTDOWN: Duration = Duration::from_secs(60);

/// A VMI is not gone when its guest stops. KubeVirt may need the entire
/// guest grace period before the launcher and finalizers can be collected.
/// Give the control plane its normal confirmation interval after that.
pub(super) fn cleanup_budget(kind: &str) -> Duration {
    let confirmation = Duration::from_secs(90);
    if kind == VMI {
        confirmation + GUEST_SHUTDOWN
    } else {
        confirmation
    }
}
pub(super) const PVC: &str = "persistentvolumeclaims";
pub(super) const DV: &str = "datavolumes";
pub(super) const PREFIX: &str = "goldenhoop.io/installation";
pub(super) const OWNER: &str = "goldenhoop.io/owner";
pub(super) const INTENT: &str = "goldenhoop.io/intent";
pub(super) fn uid(v: &Value) -> Result<Uuid> {
    v["metadata"]["uid"]
        .as_str()
        .and_then(|s| s.parse().ok())
        .filter(|u: &Uuid| !u.is_nil())
        .ok_or_else(|| conflict("Missing Kubernetes object identity"))
}
pub(super) fn check_label(v: &Value, key: &str, id: Uuid) -> bool {
    v["metadata"]["labels"][key] == id.to_string()
}
// Kubernetes serializes integer extended resources using decimal SI. The
// default device plugin capacity of 1,000 shared KVM slots arrives as "1k".
pub(super) fn has_kvm_devices(quantity: &str) -> bool {
    let (digits, multiplier) = match quantity.as_bytes().last() {
        Some(b'k') => (&quantity[..quantity.len() - 1], 1_000_u64),
        Some(b'M') => (&quantity[..quantity.len() - 1], 1_000_000),
        Some(b'G') => (&quantity[..quantity.len() - 1], 1_000_000_000),
        _ => (quantity, 1),
    };
    digits.bytes().all(|b| b.is_ascii_digit())
        && digits
            .parse::<u64>()
            .ok()
            .and_then(|n| n.checked_mul(multiplier))
            .is_some_and(|n| n > 0)
}
impl Cluster {
    pub(super) fn path(&self, kind: &str) -> String {
        let prefix = match kind {
            VMI => "apis/kubevirt.io/v1",
            DV => "apis/cdi.kubevirt.io/v1beta1",
            "uploadtokenrequests" => "apis/upload.cdi.kubevirt.io/v1beta1",
            "snapshots" => "apis/snapshot.storage.k8s.io/v1",
            _ => "api/v1",
        };
        let resource = if kind == "snapshots" {
            "volumesnapshots"
        } else {
            kind
        };
        format!("/{prefix}/namespaces/{}/{resource}", self.config.namespace)
    }
    pub(super) fn request(&self, method: Method, path: &str) -> Result<reqwest::RequestBuilder> {
        let token = zeroize::Zeroizing::new(private_file(&self.config.token_file, true)?);
        let bearer = std::str::from_utf8(&token)
            .map_err(|_| invalid("Invalid Kubernetes credential"))?
            .trim();
        if bearer.is_empty() {
            return Err(unavailable("Missing Kubernetes token"));
        }
        Ok(self
            .client
            .request(method, format!("{}{path}", self.config.api_server))
            .bearer_auth(bearer))
    }
    pub(super) async fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Option<Value>> {
        let mut q = self
            .request(method.clone(), path)?
            .timeout(Duration::from_secs(25));
        if let Some(payload) = body {
            q = q.json(payload);
        }
        let mut res = q
            .send()
            .await
            .map_err(|_| unavailable("Kubernetes request failed"))?;
        let status = res.status();
        match status {
            StatusCode::NOT_FOUND if method == Method::GET => (),
            StatusCode::CONFLICT => {
                return Err(conflict("Kubernetes object already exists or UID changed"));
            }
            s if !s.is_success() => {
                return Err(unavailable(
                    "Kubernetes admission failed. Check namespace, storage and RBAC",
                ));
            }
            _ => (),
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = res
            .chunk()
            .await
            .map_err(|_| unavailable("Incomplete Kubernetes response"))?
        {
            if bytes.len() + chunk.len() > 16 * 1024 * 1024 {
                return Err(unavailable("Kubernetes response too large"));
            }
            bytes.extend_from_slice(&chunk)
        }
        let value: Value = serde_json::from_slice(&bytes)
            .map_err(|_| unavailable("Invalid Kubernetes response"))?;
        if status == StatusCode::NOT_FOUND {
            // A removed CRD, misrouted proxy or inaccessible API must not
            // count as positive confirmation that an owned object is gone.
            let expected = path.rsplit('/').next().unwrap_or_default();
            if value["kind"] == "Status"
                && value["reason"] == "NotFound"
                && value["details"]["name"] == expected
            {
                return Ok(None);
            }
            return Err(unavailable("Kubernetes resource endpoint unavailable"));
        }
        Ok(Some(value))
    }
    pub(super) async fn get(&self, kind: &str, name: &str) -> Result<Option<Value>> {
        if !label(name) {
            return Err(invalid("Invalid object name"));
        }
        self.send(Method::GET, &format!("{}/{name}", self.path(kind)), None)
            .await
    }
    pub(super) async fn namespace(&self) -> Result<()> {
        let cfg = &self.config;
        let ns = self
            .send(
                Method::GET,
                &format!("/api/v1/namespaces/{}", cfg.namespace),
                None,
            )
            .await?
            .ok_or_else(|| unavailable("Missing dedicated QEMU namespace"))?;
        if uid(&ns)? != cfg.namespace_uid
            || !check_label(&ns, PREFIX, cfg.installation)
            || !ns["metadata"]["deletionTimestamp"].is_null()
            || ns["status"]["phase"] != "Active"
        {
            return Err(conflict("QEMU namespace ownership changed"));
        }
        Ok(())
    }
    pub(super) async fn ready(&self) -> Result<WindowsProfile> {
        self.namespace().await?;
        self.send(Method::GET, &format!("{}?limit=1", self.path(VMI)), None)
            .await?
            .ok_or_else(|| unavailable("Install KubeVirt first"))?;
        Ok(self
            .config
            .windows_optimizations
            .resolve(&self.ready_nodes().await?))
    }
    pub(super) async fn ready_nodes(&self) -> Result<Vec<Value>> {
        let nodes = self
            .send(
                Method::GET,
                "/api/v1/nodes?labelSelector=kubevirt.io%2Fschedulable%3Dtrue",
                None,
            )
            .await?;
        let mut eligible = Vec::new();
        if let Some(Value::Array(items)) =
            nodes.and_then(|mut v| v.get_mut("items").map(Value::take))
        {
            eligible = items
                .into_iter()
                .filter(|n| {
                    n["spec"]["unschedulable"] != true
                        && n["metadata"]["deletionTimestamp"].is_null()
                        && n["metadata"]["labels"]["kubernetes.io/arch"] == "amd64"
                        && n["status"]["conditions"].as_array().is_some_and(|cs| {
                            cs.iter()
                                .any(|v| v["type"] == "Ready" && v["status"] == "True")
                        })
                        && n["status"]["allocatable"]["devices.kubevirt.io/kvm"]
                            .as_str()
                            .is_some_and(has_kvm_devices)
                })
                .collect();
        }
        if eligible.is_empty() {
            return Err(unavailable("No Ready x86-64 KubeVirt node advertising KVM"));
        }
        Ok(eligible)
    }
    /// A Running VMI alone is insufficient. Check the active compute pod's
    /// node, owner and device request to reject software emulation.
    pub(super) async fn accelerated(&self, v: &Value) -> Result<bool> {
        Ok(self.active_launcher(v).await?.is_some())
    }
    pub(super) async fn active_launcher(&self, v: &Value) -> Result<Option<Value>> {
        let id = uid(v)?;
        let node = v["status"]["nodeName"]
            .as_str()
            .ok_or_else(|| unavailable("VMI did not report a node"))?;
        let path = format!(
            "{}?labelSelector=kubevirt.io%2Fcreated-by%3D{id}",
            self.path("pods")
        );
        let pods = self
            .send(Method::GET, &path, None)
            .await?
            .ok_or_else(missing)?;
        let Some(items) = pods["items"].as_array() else {
            return Err(unavailable("Unable to verify the VMI launcher"));
        };
        let mut launcher = None;
        for pod in items {
            if pod["status"]["phase"] != "Running"
                || pod["spec"]["nodeName"] != node
                || !pod["metadata"]["deletionTimestamp"].is_null()
            {
                continue;
            }
            if !check_label(pod, "kubevirt.io/created-by", id)
                || !pod["metadata"]["ownerReferences"]
                    .as_array()
                    .is_some_and(|refs| {
                        refs.iter().any(|r| {
                            r["kind"] == "VirtualMachineInstance"
                                && r["controller"] == true
                                && r["uid"] == id.to_string()
                        })
                    })
            {
                return Err(conflict("Launcher no longer belongs to the approved VMI"));
            }
            if !pod["spec"]["containers"]
                .as_array()
                .is_some_and(|containers| {
                    containers.iter().any(|c| {
                        c["name"] == "compute"
                            && c["resources"]["limits"]["devices.kubevirt.io/kvm"] == "1"
                    })
                })
            {
                return Err(unavailable("The QEMU launcher has no allocated KVM device"));
            }
            if launcher.replace(pod.clone()).is_some() {
                return Ok(None);
            }
        }
        Ok(launcher)
    }
    pub(super) fn meta(&self, name: &str, owner: Uuid, intent: Uuid) -> Value {
        json!({"name":name,"namespace":self.config.namespace,"labels":{
            "app.kubernetes.io/managed-by":"goldenhoop",
            (PREFIX):self.config.installation,(OWNER):owner,(INTENT):intent}})
    }
    pub(super) fn verify(&self, v: &Value, name: &str, owner: Uuid, intent: Uuid) -> Result<Uuid> {
        let m = &v["metadata"];
        if m["name"] != name
            || m["namespace"] != self.config.namespace
            || !check_label(v, PREFIX, self.config.installation)
            || !check_label(v, OWNER, owner)
            || !check_label(v, INTENT, intent)
        {
            return Err(conflict("Refusing a foreign Kubernetes object"));
        }
        uid(v)
    }
    pub(super) async fn ensure(
        &self,
        kind: &str,
        plan: &Value,
        owner: Uuid,
        intent: Uuid,
    ) -> Result<Value> {
        self.namespace().await?;
        let name = plan["metadata"]["name"]
            .as_str()
            .ok_or_else(|| invalid("Missing target name"))?;
        let v = if let Some(existing) = self.get(kind, name).await? {
            existing
        } else {
            self.send(Method::POST, &self.path(kind), Some(plan))
                .await?
                .ok_or_else(|| unavailable("Allocation is not confirmed"))?
        };
        self.verify(&v, name, owner, intent)?;
        if !v["metadata"]["deletionTimestamp"].is_null() {
            return Err(conflict("Object is terminating"));
        }
        Ok(v)
    }
    pub(super) async fn remove(
        &self,
        kind: &str,
        name: &str,
        owner: Uuid,
        intent: Uuid,
        expected: Option<Uuid>,
    ) -> Result<()> {
        self.namespace().await?;
        let Some(v) = self.get(kind, name).await? else {
            return Ok(());
        };
        let id = self.verify(&v, name, owner, intent)?;
        if expected.is_some_and(|want| want != id) {
            return Err(conflict("The original UID was replaced"));
        }
        if v["metadata"]["deletionTimestamp"].is_null() {
            // CDI's upload Pod owns its scratch PVC and also mounts it.
            // Foreground deletion waits for the scratch PVC while PVC
            // protection waits for the Pod to disappear. Let the GC remove
            // the dependents in the background and observe them separately.
            let policy = if kind == DV {
                "Background"
            } else {
                "Foreground"
            };
            let options = json!({"apiVersion":"v1","kind":"DeleteOptions","preconditions":{"uid":id},"propagationPolicy":policy});
            self.send(
                Method::DELETE,
                &format!("{}/{name}", self.path(kind)),
                Some(&options),
            )
            .await?;
        }
        let until = Instant::now() + cleanup_budget(kind);
        loop {
            if let Some(item) = self.get(kind, name).await? {
                if self.verify(&item, name, owner, intent)? != id {
                    return Err(conflict("Kubernetes target replaced during cleanup"));
                }
            } else {
                return Ok(());
            }
            if Instant::now() >= until {
                return Err(unavailable("Awaiting confirmed Kubernetes cleanup"));
            }
            sleep(Duration::from_millis(750)).await;
        }
    }
}
