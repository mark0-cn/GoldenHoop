//! The only Pod the disk provider may create is this single-purpose helper.
//! The chart enforces the same contract at admission, before scheduling.
use super::*;

pub(super) const POD: &str = "pods";
const SERVICE: &str = "gh-system-copy";
const APP: &str = "goldenhoop.io/offline-copy";

impl Job {
    pub(super) fn plan(&self, c: &Cluster) -> Value {
        let mut meta = c.meta(&self.pod(), self.view.result_id, self.intent);
        meta["labels"][APP] = json!("true");
        json!({
            "apiVersion":"v1","kind":"Pod","metadata":meta,
            "spec":{
                "serviceAccountName":SERVICE,"automountServiceAccountToken":false,
                "enableServiceLinks":false,"restartPolicy":"Never","activeDeadlineSeconds":7200,
                "terminationGracePeriodSeconds":5,
                "nodeSelector":{"kubernetes.io/arch":"amd64","kubevirt.io/schedulable":"true"},
                "securityContext":{"runAsNonRoot":true,"runAsUser":107,"runAsGroup":107,
                    "seccompProfile":{"type":"RuntimeDefault"}},
                "containers":[{
                    "name":"copy","image":self.helper,"imagePullPolicy":"IfNotPresent",
                    "args":["copy-system-disk",self.view.bytes.to_string()],
                    "terminationMessagePath":"/dev/termination-log","terminationMessagePolicy":"File",
                    "securityContext":{"allowPrivilegeEscalation":false,"readOnlyRootFilesystem":true,"capabilities":{"drop":["ALL"]}},
                    "resources":{"requests":{"cpu":"100m","memory":"32Mi"},"limits":{"cpu":"1","memory":"128Mi"}},
                    "volumeMounts":[{"name":"source","mountPath":"/input","readOnly":true},
                                    {"name":"target","mountPath":"/output"}]
                }],
                "volumes":[
                    {"name":"source","persistentVolumeClaim":{"claimName":self.source_name,"readOnly":true}},
                    {"name":"target","persistentVolumeClaim":{"claimName":self.target()}}
                ]
            }
        })
    }
    pub(super) fn verify_pod(&self, c: &Cluster, v: &Value) -> Result<Uuid> {
        let id = c.verify(v, &self.pod(), self.view.result_id, self.intent)?;
        let s = &v["spec"];
        let p = &s["containers"][0];
        let volumes = &s["volumes"];
        let mounts = &p["volumeMounts"];
        let security = &p["securityContext"];
        if self.pod_uid.is_some_and(|expected| expected != id)
            || v["metadata"]["labels"][APP] != "true"
            || !v["metadata"]["deletionTimestamp"].is_null()
            || s["serviceAccountName"] != SERVICE
            || s["automountServiceAccountToken"] != false
            || s["enableServiceLinks"] != false
            || s["restartPolicy"] != "Never"
            || s["securityContext"]["runAsUser"] != 107
            || s["securityContext"]["runAsGroup"] != 107
            || s["securityContext"]["seccompProfile"]["type"] != "RuntimeDefault"
            || ["hostNetwork", "hostPID", "hostIPC", "shareProcessNamespace"]
                .iter()
                .any(|k| s[*k] == true)
            || ["initContainers", "ephemeralContainers"]
                .iter()
                .any(|k| !s[*k].is_null() && s[*k] != json!([]))
            || s["containers"].as_array().is_none_or(|l| l.len() != 1)
            || p["image"] != self.helper
            || p["name"] != "copy"
            || p["args"] != json!(["copy-system-disk", self.view.bytes.to_string()])
            || ["env", "envFrom", "command", "volumeDevices"]
                .iter()
                .any(|k| !p[*k].is_null() && p[*k] != json!([]))
            || security["allowPrivilegeEscalation"] != false
            || security["readOnlyRootFilesystem"] != true
            || security["capabilities"]["drop"] != json!(["ALL"])
            || security["privileged"] == true
            || volumes.as_array().is_none_or(|a| a.len() != 2)
            || mounts.as_array().is_none_or(|a| a.len() != 2)
            || mounts[0]["name"] != "source"
            || mounts[0]["mountPath"] != "/input"
            || mounts[0]["readOnly"] != true
            || mounts[1]["name"] != "target"
            || mounts[1]["mountPath"] != "/output"
            || mounts[1]["readOnly"] == true
            || volumes[0]["name"] != "source"
            || volumes[0]["persistentVolumeClaim"]["claimName"] != self.source_name
            || volumes[0]["persistentVolumeClaim"]["readOnly"] != true
            || volumes[1]["name"] != "target"
            || volumes[1]["persistentVolumeClaim"]["claimName"] != self.target()
            || volumes[1]["persistentVolumeClaim"]["readOnly"] == true
            || self.source_name == self.target()
        {
            return Err(conflict(
                "The offline disk Pod or its volume bindings changed",
            ));
        }
        Ok(id)
    }
    pub(super) fn receipt(&mut self, v: &Value) -> Result<()> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Receipt {
            bytes: u64,
            written: u64,
            sha256: String,
            original_sha256: String,
        }
        let status = &v["status"];
        let s = &status["containerStatuses"][0];
        let done = &s["state"]["terminated"];
        let failure = || conflict("Unable to confirm a complete system disk copy");
        if status["phase"] != "Succeeded"
            || status["containerStatuses"]
                .as_array()
                .is_none_or(|a| a.len() != 1)
            || s["name"] != "copy"
            || s["restartCount"] != 0
            || done["exitCode"] != 0
        {
            return Err(failure());
        }
        let result: Receipt = serde_json::from_str(done["message"].as_str().ok_or_else(failure)?)
            .map_err(|_| failure())?;
        let padded = self.view.action == CopyAction::Prepare
            && result.bytes > self.view.bytes
            && result.bytes == crate::qemu::capacity::provisioned_bytes(self.view.bytes);
        if (!padded && (result.bytes != self.view.bytes || result.sha256 != result.original_sha256))
            || !digest(&result.original_sha256)
            || result.written > result.bytes
            || !digest(&result.sha256)
            || self
                .expected
                .as_ref()
                .is_some_and(|h| h != &result.original_sha256)
        {
            return Err(failure());
        }
        self.view.bytes = result.bytes;
        self.view.sha256 = Some(result.sha256);
        self.view.written = Some(result.written);
        Ok(())
    }
}
