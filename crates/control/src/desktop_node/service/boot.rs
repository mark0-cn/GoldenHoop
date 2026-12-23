//! Boot-time QEMU operations for an owned, paused KubeVirt guest. All device
//! names, QMP operations and block graph edges are selected here.
use super::*;
use std::time::{Duration, Instant};

fn slot_name(slot: Slot) -> (&'static str, &'static str, u64) {
    match slot {
        Slot::System => ("ua-system", "gh-system", 1),
        Slot::Project => ("ua-project", "gh-project", 0),
    }
}
fn block(blocks: &Value, slot: Slot) -> Result<&Value> {
    let (id, _, _) = slot_name(slot);
    let mut iter = blocks
        .as_array()
        .ok_or(UNSUPPORTED)?
        .iter()
        .filter(|b| b["qdev"] == id);
    let v = &iter.next().ok_or(IDENTITY)?["inserted"];
    if iter.next().is_some() || v["ro"] != false || v["drv"] != "qcow2" {
        return Err(IDENTITY);
    }
    Ok(v)
}
fn original(node: &str) -> bool {
    node.strip_prefix("libvirt-")
        .and_then(|s| s.strip_suffix("-format"))
        .is_some_and(|id| id.parse::<u32>().is_ok())
}
fn port(entry: &Value) -> Option<u32> {
    if entry["type"] != "child<pcie-root-port>" {
        return None;
    }
    let name = entry["name"].as_str()?;
    let n = name.strip_prefix("pci.")?.parse::<u32>().ok()?;
    (n > 0 && format!("pci.{n}") == name).then_some(n)
}
impl Machine {
    fn stopped(&self) -> Result<()> {
        let state = self.monitor("query-status", None)?;
        if state["running"] != false
            || !matches!(state["status"].as_str(), Some("prelaunch" | "paused"))
        {
            return Err(BUSY);
        }
        Ok(())
    }
    fn components(&self) -> Result<Value> {
        self.monitor("qom-list", Some(json!({"path":"/machine/peripheral"})))
    }
    fn add(&self, driver: &str, id: &str, bus: &str, addr: Option<&str>) -> Result<()> {
        let list = self.components()?;
        if let Some(now) = list
            .as_array()
            .ok_or(UNSUPPORTED)?
            .iter()
            .find(|e| e["name"] == id)
        {
            return if now["type"] == format!("child<{driver}>") {
                Ok(())
            } else {
                Err(IDENTITY)
            };
        }
        let mut args = json!({"driver":driver,"bus":bus,"id":id});
        if let Some(address) = addr {
            args["addr"] = json!(address)
        }
        self.monitor("device_add", Some(args))?;
        Ok(())
    }
    pub(super) fn pointer(&self) -> Result<Reply> {
        self.stopped()?;
        // Older Windows images lack xHCI. Add a built-in UHCI controller
        // before firmware enumerates PCI; live hotplug alone is insufficient.
        let devices = self.components()?;
        let items = devices.as_array().ok_or(UNSUPPORTED)?;
        if !items
            .iter()
            .any(|x| x["name"] == "ghbridge" && x["type"] == "child<pcie-pci-bridge>")
        {
            let mut ports: Vec<_> = items.iter().filter_map(port).collect();
            ports.sort_unstable();
            let mut found = false;
            for p in ports {
                let bus = format!("pci.{p}");
                let query = self.monitor(
                    "qom-list",
                    Some(json!({"path":format!("/machine/peripheral/{bus}/{bus}")})),
                )?;
                if query.as_array().is_some_and(|entries| {
                    entries
                        .iter()
                        .all(|e| e["name"].as_str().is_some_and(|s| !s.starts_with("child[")))
                }) {
                    self.add("pcie-pci-bridge", "ghbridge", &bus, None)?;
                    found = true;
                    break;
                }
            }
            if !found {
                return Err(UNSUPPORTED);
            }
        }
        self.add("piix3-usb-uhci", "ghhid", "ghbridge", Some("0x1"))?;
        self.add("usb-tablet", "ghpointer", "ghhid.0", None)?;
        let mice = self.monitor("query-mice", None)?;
        if !mice
            .as_array()
            .is_some_and(|rows| rows.iter().any(|e| e["absolute"] == true))
        {
            return Err(VERIFY);
        }
        Ok(Reply::Prepared)
    }
    pub(super) fn active_layer(&self, slot: Slot, serial: Uuid) -> Result<bool> {
        let (_, name, depth) = slot_name(slot);
        let blocks = self.monitor("query-block", None)?;
        let target = block(&blocks, slot)?;
        if target["node-name"] != name {
            return Ok(false);
        }
        let sets = self.monitor("query-fdsets", None)?;
        let expected = format!("gh-storage-{serial}");
        if target["backing_file_depth"] != depth + 1
            || !sets.as_array().is_some_and(|sets| {
                sets.iter().any(|s| {
                    s["fds"]
                        .as_array()
                        .is_some_and(|fds| fds.iter().any(|f| f["opaque"] == expected))
                })
            })
        {
            return Err(IDENTITY);
        }
        Ok(true)
    }
    pub(super) fn attach(
        &self,
        slot: Slot,
        bytes: u64,
        initialize: bool,
        serial: Uuid,
    ) -> Result<Reply> {
        self.stopped()?;
        if serial.is_nil() || bytes < 512 || !bytes.is_multiple_of(512) {
            return Err(INVALID);
        }
        if self.active_layer(slot, serial)? {
            return Ok(Reply::Prepared);
        }
        let blocks = self.monitor("query-block", None)?;
        let device = block(&blocks, slot)?;
        let old = device["node-name"]
            .as_str()
            .filter(|s| original(s))
            .ok_or(IDENTITY)?;
        let (_, new, depth) = slot_name(slot);
        if device["backing_file_depth"] != depth
            || device["image"]["virtual-size"] != bytes
            || self.monitor("query-status", None)?["status"] != "prelaunch"
        {
            return Err(IDENTITY);
        }
        // Accept no arbitrary host path. The worker passes a private, bounded
        // disk by descriptor over the authenticated socket only after this ack.
        respond(Reply::Descriptor).map_err(|_| UNAVAILABLE)?;
        let mut file =
            goldenhoop_runtime::descriptor::receive_blocking(&io::stdin()).map_err(|_| IDENTITY)?;
        volume::prepare(&mut file, slot, bytes, initialize, serial)?;
        let id = self.pass_file(&file, serial)?;
        let file = json!({"driver":"file","filename":format!("/dev/fdset/{id}")});
        self.monitor(
            "blockdev-add",
            Some(json!({"driver":"qcow2","file":file,"node-name":new,"backing":null})),
        )?;
        self.monitor("blockdev-snapshot", Some(json!({"node":old,"overlay":new})))?;
        if !self.active_layer(slot, serial)? {
            return Err(VERIFY);
        }
        Ok(Reply::Prepared)
    }
    fn has_point(&self, tag: &str) -> Result<bool> {
        let blocks = self.monitor("query-block", None)?;
        let dev = block(&blocks, Slot::System)?;
        if dev["node-name"] != "gh-system"
            || dev["backing_file_depth"] != 2
            || blocks.as_array().is_none_or(|l| l.len() != 1)
        {
            return Err(IDENTITY);
        }
        Ok(dev["image"]["snapshots"].as_array().is_some_and(|points| {
            points
                .iter()
                .any(|p| p["name"] == tag && p["vm-state-size"].as_u64().is_some_and(|v| v > 0))
        }))
    }
    pub(super) fn hibernate(&self, op: Operation, point: Uuid) -> Result<Reply> {
        self.stopped()?;
        let cmd = match op {
            Operation::Save => "snapshot-save",
            Operation::Restore => "snapshot-load",
            Operation::Delete => "snapshot-delete",
        };
        let tag = format!("gh-sleep-{}", point.simple());
        let id = format!("gh-{cmd}-{}", point.simple());
        let jobs = self.monitor("query-jobs", None)?;
        let list = jobs.as_array().ok_or(FAILED)?;
        if list
            .iter()
            .any(|s| s["id"] != id && s["status"] != "concluded")
        {
            return Err(BUSY);
        }
        if !list.iter().any(|s| s["id"] == id) {
            let present = self.has_point(&tag)?;
            if present && op == Operation::Save || !present && op == Operation::Delete {
                return Ok(Reply::Prepared);
            }
            if !present && op == Operation::Restore {
                return Err(IDENTITY);
            }
            let mut args = json!({"job-id":id,"tag":tag,"devices":["gh-system"]});
            if op != Operation::Delete {
                args["vmstate"] = json!("gh-system")
            }
            self.monitor(cmd, Some(args))?;
        }
        let start = Instant::now();
        loop {
            let jobs = self.monitor("query-jobs", None)?;
            let job = jobs
                .as_array()
                .and_then(|jobs| jobs.iter().find(|j| j["id"] == id && j["type"] == cmd))
                .ok_or(VERIFY)?;
            if job["status"] == "concluded" {
                if !job["error"].is_null() || self.has_point(&tag)? == (op == Operation::Delete) {
                    return Err(VERIFY);
                }
                self.stopped()?;
                return Ok(Reply::Prepared);
            }
            if start.elapsed() > Duration::from_secs(60) {
                return Err(BUSY);
            }
            std::thread::sleep(Duration::from_millis(250))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pci_and_disk_names_are_not_caller_supplied() {
        let p = |n| port(&json!({"name":n,"type":"child<pcie-root-port>"}));
        assert_eq!(p("pci.10"), Some(10));
        for bad in ["pci.0", "pci.01", "pci.2/other", "cpu.1"] {
            assert!(p(bad).is_none())
        }
        assert!(original("libvirt-2-format"));
        assert!(!original("gh-system"));
        let disk = json!({"qdev":"ua-system","inserted":{"driver":"raw","ro":false}});
        assert!(block(&json!([disk]), Slot::System).is_err());
    }
}
