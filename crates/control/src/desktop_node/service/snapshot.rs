//! Internal QCOW2 snapshots of one complete VM. Never operate on the
//! backing image, an arbitrary device, a foreign snapshot or an unrelated job.
use super::*;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};

const TAG: &str = "ghvm1-";
const JOB: &str = "ghdesk-";
fn snapshot_tag(id: Uuid, name: &str) -> String {
    format!("{TAG}{}-{}", id.simple(), B64.encode(name))
}
fn point(rec: &Value) -> Option<Point> {
    let tag = rec["name"].as_str()?.strip_prefix(TAG)?;
    let (key, label) = tag.split_once('-')?;
    let id = Uuid::parse_str(key).ok()?;
    let name = String::from_utf8(B64.decode(label).ok()?).ok()?;
    let bytes = rec["vm-state-size"].as_u64()?;
    if id.is_nil() || !valid_label(&name) || bytes == 0 || rec["name"] != snapshot_tag(id, &name) {
        return None;
    }
    Some(Point {
        id,
        name,
        bytes,
        created_at: rec["date-sec"].as_i64()?,
    })
}
fn command(op: Operation) -> &'static str {
    match op {
        Operation::Save => "snapshot-save",
        Operation::Restore => "snapshot-load",
        Operation::Delete => "snapshot-delete",
    }
}
fn job_name(a: &Action) -> String {
    let verb = match a.operation {
        Operation::Save => "s",
        Operation::Restore => "r",
        Operation::Delete => "d",
    };
    format!(
        "{JOB}{verb}-{}-{}",
        a.id.simple(),
        a.target.unwrap_or(a.id).simple()
    )
}
fn job(rec: &Value) -> Option<Job> {
    let key = rec["id"].as_str()?.strip_prefix(JOB)?;
    let (verb, ids) = key.split_once('-')?;
    let (id, point) = ids.split_once('-')?;
    let operation = match verb {
        "s" => Operation::Save,
        "r" => Operation::Restore,
        "d" => Operation::Delete,
        _ => return None,
    };
    if rec["type"] != command(operation) {
        return None;
    }
    let id = Uuid::parse_str(id).ok()?;
    let target = Uuid::parse_str(point).ok()?;
    if id.is_nil() || target.is_nil() || operation == Operation::Save && id != target {
        return None;
    }
    let phase = if rec["status"] != "concluded" {
        Phase::Pending
    } else if rec.get("error").is_some_and(|s| !s.is_null()) {
        Phase::Failed
    } else {
        Phase::Ready
    };
    Some(Job {
        id,
        operation,
        target,
        phase,
    })
}
fn check_disk(blocks: &Value) -> Result<(String, Vec<Point>)> {
    let [disk] = blocks.as_array().ok_or(UNSUPPORTED)?.as_slice() else {
        return Err(UNSUPPORTED);
    };
    let inserted = &disk["inserted"];
    let node = inserted["node-name"].as_str().ok_or(UNSUPPORTED)?;
    if disk["qdev"] != "ua-system"
        || inserted["ro"] != false
        || inserted["drv"] != "qcow2"
        || !(node == "gh-system" && inserted["backing_file_depth"] == 2
            || inserted["backing_file_depth"] == 1
                && inserted["image"]["filename"]
                    == "/var/run/kubevirt-ephemeral-disks/disk-data/system/disk.qcow2"
                && node
                    .strip_prefix("libvirt-")
                    .and_then(|n| n.strip_suffix("-format"))
                    .is_some_and(|n| n.parse::<u32>().is_ok()))
    {
        return Err(UNSUPPORTED);
    }
    let mut list = Vec::new();
    if let Some(items) = inserted["image"].get("snapshots") {
        for r in items.as_array().ok_or(UNSUPPORTED)? {
            let p = point(r).ok_or(UNSUPPORTED)?;
            if list.iter().any(|a: &Point| a.id == p.id) {
                return Err(IDENTITY);
            }
            list.push(p);
        }
    }
    list.sort_by_key(|e| std::cmp::Reverse(e.created_at));
    Ok((node.to_owned(), list))
}
impl Machine {
    fn last(&self) -> Result<Option<(String, Job)>> {
        let jobs = self.monitor("query-jobs", None)?;
        let mut last = None;
        for item in jobs.as_array().ok_or(FAILED)? {
            if let Some(job) = job(item) {
                if last.is_some() {
                    return Err(BUSY);
                }
                last = Some((item["id"].as_str().ok_or(FAILED)?.to_owned(), job))
            } else if item["status"] != "concluded" {
                return Err(BUSY);
            }
        }
        Ok(last)
    }
    pub(super) fn in_progress(&self) -> Result<bool> {
        Ok(self.last()?.is_some_and(|(_, j)| j.phase == Phase::Pending))
    }
    fn running(&self) -> Result<bool> {
        Ok(self.monitor("query-status", None)?["running"] == true)
    }
    pub(super) fn status(&self, native: bool) -> Result<Reply> {
        let mut job = None;
        let mut capable = false;
        let mut points = Vec::new();
        if native {
            job = self.last()?.map(|(_, job)| job);
            if job.is_some_and(|j| j.phase == Phase::Pending) {
                return Ok(Reply::Status(View {
                    upload: false,
                    native: true,
                    points,
                    job,
                }));
            }
            if let Ok((_, items)) = check_disk(&self.monitor("query-block", None)?) {
                capable = self.running()?;
                points = items;
                if let Some(ref mut j) = job
                    && j.phase == Phase::Ready
                    && (!capable
                        || (points.iter().any(|r| r.id == j.target)
                            == (j.operation == Operation::Delete)))
                {
                    j.phase = Phase::Failed;
                }
            }
        }
        let upload = self.supports_files();
        Ok(Reply::Status(View {
            upload,
            native: capable,
            points,
            job,
        }))
    }
    pub(super) fn mutate(&self, action: Action, space: Option<u64>) -> Result<Reply> {
        let prev = self.last()?;
        let id = job_name(&action);
        if let Some((tag, prior)) = &prev
            && tag == &id
        {
            return Ok(Reply::Started { job: *prior });
        }
        if prev.as_ref().map(|(_, p)| p.id) != action.previous
            || prev
                .as_ref()
                .is_some_and(|(_, j)| j.phase == Phase::Pending)
            || !self.running()?
        {
            return Err(BUSY);
        }
        let (node, points) = check_disk(&self.monitor("query-block", None)?)?;
        let target = action.target.unwrap_or(action.id);
        let existing = points.iter().find(|r| r.id == target);
        let label = match action.operation {
            Operation::Save => {
                if existing.is_some() {
                    return Err(IDENTITY);
                }
                let ram = self.monitor("query-memory-size-summary", None)?["base-memory"]
                    .as_u64()
                    .ok_or(CAPACITY)?;
                let floor = env::var("GH_DESKTOP_RESERVE_MIB")
                    .ok()
                    .and_then(|v| v.parse::<u32>().ok())
                    .filter(|v| *v > 0)
                    .ok_or(CAPACITY)?;
                if space.ok_or(CAPACITY)? < ram.saturating_add(u64::from(floor) << 20) {
                    return Err(CAPACITY);
                }
                if self.monitor("query-migrate", None)?["blocked-reasons"]
                    .as_array()
                    .is_some_and(|r| !r.is_empty())
                {
                    return Err(UNSUPPORTED);
                }
                action.name.as_deref().ok_or(INVALID)?
            }
            _ => existing.ok_or(IDENTITY)?.name.as_str(),
        };
        let mut args = json!({"job-id":id,"tag":snapshot_tag(target,label),"devices":[node]});
        if action.operation != Operation::Delete {
            args["vmstate"] = json!(node);
        }
        if let Some((name, _)) = prev {
            self.monitor("job-dismiss", Some(json!({"id":name})))?;
        }
        self.monitor(command(action.operation), Some(args))?;
        Ok(Reply::Started {
            job: Job {
                id: action.id,
                target,
                operation: action.operation,
                phase: Phase::Pending,
            },
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn points_are_owned_full_machine_points_only() {
        let id = Uuid::new_v4();
        let p = json!({"name":snapshot_tag(id,"编译前"),"vm-state-size":41,"date-sec":100});
        assert_eq!(point(&p).unwrap().name, "编译前");
        let mut bad = p.clone();
        bad["vm-state-size"] = json!(0);
        assert!(point(&bad).is_none());
        bad = p.clone();
        bad["name"] = json!("other");
        assert!(point(&bad).is_none());
        let mut disk = json!({"qdev":"ua-system","inserted":{"node-name":"libvirt-1-format","drv":"qcow2","ro":false,"backing_file_depth":1,"image":{"filename":"/var/run/kubevirt-ephemeral-disks/disk-data/system/disk.qcow2","snapshots":[p]}}});
        assert!(check_disk(&json!([disk])).is_ok());
        assert!(check_disk(&json!([disk, disk])).is_err());
        disk["inserted"]["drv"] = json!("raw");
        assert!(check_disk(&json!([disk])).is_err());
    }
    #[test]
    fn job_state_cannot_hide_failure() {
        let a = Action {
            id: Uuid::new_v4(),
            previous: None,
            operation: Operation::Restore,
            target: Some(Uuid::new_v4()),
            name: None,
        };
        let mut j = json!({"type":"snapshot-load","status":"running","id":job_name(&a)});
        assert_eq!(job(&j).unwrap().phase, Phase::Pending);
        j["status"] = json!("concluded");
        assert_eq!(job(&j).unwrap().phase, Phase::Ready);
        j["error"] = json!("failed");
        assert_eq!(job(&j).unwrap().phase, Phase::Failed);
        j["id"] = json!("unrelated");
        assert!(job(&j).is_none());
    }
}
