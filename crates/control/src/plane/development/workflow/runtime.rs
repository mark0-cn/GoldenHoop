//! Native adapters: use the same workspace admission, tool grants, scheduler
//! and cleanup acknowledgement as the interactive workbench.
use super::*;
use base64::Engine as _;
use goldenhoop_control::qemu::desktop::{self, Operation, Phase, Reply};
use goldenhoop_protocol::{CleanupState, EventKind, Execution, ExecutionState, qemu};
use library::Origin;
use runs::{Definition, Delivery, Stage, Step};

fn launch(t: &Target, title: &str, p: &Plan) -> R<LaunchSandbox> {
    let Target::Template {
        environment,
        network,
        cpu_millis,
        memory_mib,
        desktop,
        allow_hosts,
    } = t
    else {
        return Err(invalid());
    };
    let mut spec = LaunchSandbox::new(environment);
    spec.name = title.to_owned();
    spec.desktop = *desktop;
    spec.network = *network;
    spec.allow_hosts = allow_hosts.iter().cloned().collect();
    spec.memory_mib = *memory_mib;
    spec.cpu_millis = *cpu_millis;
    spec.ttl_seconds = Some(p.ttl_seconds);
    Ok(spec)
}

impl Context<'_> {
    async fn proposal(&self, t: &Target, title: &str, p: &Plan) -> R<Workspace> {
        self.user.dev_permit(true, Network::Offline)?;
        let mut spec = launch(t, title, p)?;
        self.user.dev_permit(true, spec.network)?;
        if qemu::version(&spec.environment).is_some() {
            let provider = self.hub.qemu.as_ref().ok_or_else(gone)?;
            let (image, defaults) = provider
                .selected_with_boot_defaults(&spec.environment, true)
                .map_err(vm::fault)?;
            if !image.spec.managed {
                spec.desktop = true
            }
            if let Some(defaults) = boot_map(self.hub, Some(self.space))
                .await?
                .get(&image.id)
                .copied()
                .or(defaults)
            {
                spec.cpu_millis.get_or_insert(defaults.cpu_millis);
                spec.memory_mib.get_or_insert(defaults.memory_mib);
            }
        }
        let mut w = Workspace::from_launch(self.actor, spec)?;
        w.space = (self.actor != self.space).then_some(self.space);
        w.extra_hosts
            .retain(|h| !self.hub.defaults.borrow().domains.contains(h));
        self.user
            .check_environment(self.hub, &w.settings, w.space)
            .await?;
        if w.settings.display.is_some()
            && !w.settings.vm()
            && !self.hub.displays.contains(&w.settings.environment)
        {
            return Err(bad("The selected environment has no graphical desktop"));
        }
        Ok(w)
    }

    pub(super) async fn validate_target(&self, t: &Target, p: &Plan, files: &[Entry]) -> R<()> {
        let (console, w) = match t {
            Target::Sandbox { sandbox_id } => {
                let (w, profile) = self.runtime(*sandbox_id).await?;
                (profile == qemu::CONSOLE, w)
            }
            Target::Template { .. } => {
                if self.bound() {
                    return Err(denied());
                }
                let w = self.proposal(t, "check", p).await?;
                let console =
                    w.settings.vm() && !self.hub.approved_vm(&w.settings, true)?.spec.managed;
                (console, Some(w))
            }
        };
        if p.outputs.iter().any(|v| v == "@screen.png") && (!console || p.mode != Mode::Manual) {
            return Err(bad(
                "A desktop screenshot requires an explicit manual Windows test",
            ));
        }
        if console {
            if matches!(p.mode, Mode::Command | Mode::Handoff) {
                return Err(bad("Automatic commands require a managed image"));
            }
            let w = w.ok_or_else(gone)?;
            let image = self.hub.approved_vm(&w.settings, true)?;
            let rights = self.user.disk_permissions(&image, w.space).await?;
            if image.admin_only && !rights.as_ref().is_some_and(|r| r.can_use) {
                return Err(denied());
            }
            let r = self.hub.qemu.as_ref().ok_or_else(gone)?;
            if p.snapshot
                && (!r.native_enabled()
                    || !w.settings.temporary
                    || !rights.is_some_and(|r| r.can_snapshot && r.can_use))
            {
                return Err(bad(
                    "Native snapshot requires an authorized temporary desktop",
                ));
            }
            if (!files.is_empty() || !p.outputs.is_empty())
                && (image.spec.os != qemu::Guest::Windows || r.upload_limit() == 0)
            {
                return Err(bad("Windows guest file service required"));
            }
            if !matches!(p.destination.as_str(), "" | "desktop")
                || files
                    .iter()
                    .any(|f| f.size > r.upload_limit() || !desktop::valid_file(leaf(&f.path)))
                || p.outputs.iter().any(|f| !desktop::export_name(f))
            {
                return Err(bad(
                    "Use public desktop file names within the transfer limit",
                ));
            }
        } else {
            if p.snapshot {
                return Err(bad("Native QEMU snapshots are unavailable for this target"));
            }
            if files
                .iter()
                .any(|f| f.size > goldenhoop_protocol::WORKSPACE_FILE_LIMIT)
                && (self.bound()
                    || w.as_ref()
                        .is_none_or(|w| w.settings.vm() || w.settings.memory))
            {
                return Err(bad("Selected agent cannot stream this file size"));
            }
        }
        Ok(())
    }

    pub(super) async fn admit(&self, s: &mut Step, def: &Definition) -> R<()> {
        self.validate_target(&s.target, &def.plan, &def.files)
            .await?;
        match &s.target {
            Target::Sandbox { sandbox_id } => {
                let (ws, profile) = self.runtime(*sandbox_id).await?;
                s.sandbox_id = Some(*sandbox_id);
                s.environment = profile;
                if let Some(w) = ws {
                    s.workspace = Some(w.id);
                    s.generation = w.generation;
                    s.name = w.settings.name;
                    s.environment = w.settings.environment;
                }
                let sandbox = self
                    .root
                    .store()?
                    .sandbox(*sandbox_id)
                    .await
                    .map_err(vm::fault)?
                    .sandbox;
                s.sandbox_expires_at = Some(sandbox.expires_at.timestamp_millis());
                s.image = sandbox.image;
                s.to(Stage::Transferring)
            }
            Target::Template { .. } => {
                let store = self.root.store()?;
                let w = self.proposal(&s.target, &s.name, &def.plan).await?;
                let settings = &w.settings;
                let b = store.budget().await.map_err(vm::fault)?;
                b.require_fresh().map_err(vm::fault)?;
                let usage = store.capacity_usage().await.map_err(vm::fault)?;
                for (metric, need) in [
                    (Metric::Sandboxes, 1),
                    (Metric::MemoryMib, settings.memory_mib),
                    (Metric::CpuMillis, u64::from(settings.cpu_millis)),
                ] {
                    if need
                        > cap(
                            &b.effective(self.actor, &settings.environment),
                            metric,
                            u64::MAX,
                        )
                    {
                        return Err(bad("Requested resources exceed this environment's policy"));
                    }
                    if usage
                        .check(&b, self.actor, &settings.environment, metric, need)
                        .is_err()
                    {
                        s.waiting = format!("Waiting for {metric:?} capacity");
                        return Ok(());
                    }
                }
                let key = format!("workflow-{}", s.id);
                let fp = goldenhoop_store::fingerprint(&(&s.target, &s.name, s.run))
                    .map_err(|_| invalid())?;
                let id = store
                    .claim_workspace(
                        self.actor,
                        w.id,
                        &w.settings.name,
                        &catalog::encode(&w)?,
                        &key,
                        &fp,
                    )
                    .await
                    .map_err(vm::fault)?;
                s.workspace = Some(id);
                s.to(Stage::Starting)
            }
        }
        s.started_at = Some(now());
        s.reason.clear();
        Ok(())
    }
    pub(super) async fn provision(
        &self,
        s: &mut Step,
        config: &Config,
        limit: Arc<Semaphore>,
    ) -> R<()> {
        let id = s.workspace.ok_or_else(gone)?;
        let _lock = self
            .hub
            .workspace_lock(id)?
            .try_lock_owned()
            .map_err(|_| busy())?;
        let mut w = self.hub.read(self.actor, id).await?;
        if !w.settings.temporary
            || w.settings.environment != s.environment
            || w.original_lease != Some(w.lease)
        {
            return Err(busy());
        }
        self.user
            .check_environment(self.hub, &w.settings, w.space)
            .await?;
        self.user.check_display(config, &w.settings)?;
        let opened = if w.ready {
            Ok(())
        } else {
            self.user
                .open_workspace(config, limit, self.hub, &mut w)
                .await
        };
        s.sandbox_id = w.sandbox;
        s.generation = w.generation;
        opened?;
        if !w.ready {
            return Err(busy());
        }
        let stored = self
            .root
            .store()?
            .sandbox(s.sid()?)
            .await
            .map_err(vm::fault)?;
        if stored.sandbox.state != SandboxState::Running {
            return Err(busy());
        }
        s.sandbox_expires_at = Some(stored.sandbox.expires_at.timestamp_millis());
        s.image = stored.sandbox.image;
        self.associate(id, &[]).await?;
        s.to(Stage::Transferring);
        Ok(())
    }

    pub(super) async fn transfer(&self, s: &mut Step, d: &Definition) -> R<()> {
        let sid = s.sid()?;
        let _lock = self
            .hub
            .workspace_lock(s.workspace.unwrap_or(sid))?
            .try_lock_owned()
            .map_err(|_| busy())?;
        if let Some(f) = d.files.get(s.delivered.len()) {
            let current = self.entry(f.id).await?;
            if f.sha256 != current.sha256 || current.path != f.path {
                return Err(mismatch());
            }
            let name = self.send_file(sid, f, &d.plan.destination).await?;
            s.delivered.push(Delivery {
                file: f.id,
                name,
                sha256: f.sha256.clone(),
                bytes: f.size,
            });
            s.reason.clear();
            self.event("delivered", Some(f.id), &sid.to_string())
                .await?;
        }
        if s.delivered.len() == d.files.len() {
            if d.plan.snapshot {
                s.to(Stage::Snapshotting)
            } else {
                s.after_input(&d.plan)
            }
        }
        Ok(())
    }

    pub(super) async fn checkpoint(&self, s: &mut Step, p: &Plan) -> R<()> {
        let sid = s.sid()?;
        let id = s.workspace.ok_or_else(gone)?;
        let _lock = self
            .hub
            .workspace_lock(id)?
            .try_lock_owned()
            .map_err(|_| busy())?;
        let w = self.hub.read(self.actor, id).await?;
        let a = self.user.desktop_access(self.hub, &w, sid).await?;
        if !a.snapshot {
            return Err(denied());
        }
        let operation = if s.state == Stage::Restoring {
            Operation::Restore
        } else {
            Operation::Save
        };
        let op = *s
            .snapshot_op
            .get_or_insert_with(|| fingerprint_id("workflow-point", s.id, "save"));
        let Reply::Status(view) = a
            .registry
            .invoke(a.target, desktop::Request::Inspect)
            .await
            .map_err(vm::fault)?
        else {
            return Err(busy());
        };
        if !view.native {
            return Err(bad("No native snapshot support on the current launcher"));
        }
        if let Some(j) = view.job
            && j.id == op
        {
            if j.operation != operation || j.target != s.snapshot.unwrap_or(op) {
                return Err(busy());
            }
            if j.phase == Phase::Pending {
                return Ok(());
            }
            a.registry
                .reconcile_native(&a.target, &view)
                .map_err(vm::fault)?;
            if j.phase != Phase::Ready || !view.points.iter().any(|p| p.id == j.target) {
                return Err(bad("Native snapshot did not complete"));
            }
            s.snapshot = Some(j.target);
            if operation == Operation::Restore {
                s.snapshot_op = None;
                s.outputs.clear();
                s.attempt += 1;
                s.release_at = None;
                s.execution = None;
                s.exit_code = None;
                s.verdict = None;
                s.reason.clear();
                s.collection_error = false;
                s.to(Stage::Manual)
            } else {
                s.after_input(p)
            }
            return Ok(());
        }
        if view.job.is_some_and(|j| j.phase == Phase::Pending) {
            return Err(busy());
        }
        let request = desktop::Action {
            id: op,
            operation,
            target: if operation == Operation::Restore {
                s.snapshot
            } else {
                None
            },
            name: (operation == Operation::Save)
                .then(|| format!("Initial {}", &s.id.simple().to_string()[..12])),
            previous: view.job.map(|j| j.id),
        };
        let req = Request::builder()
            .method(Method::POST)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(encode(&request)?))
            .map_err(|_| invalid())?;
        a.perform(req, "snapshots").await?;
        self.event(
            if operation == Operation::Restore {
                "restore"
            } else {
                "snapshot"
            },
            Some(op),
            &sid.to_string(),
        )
        .await?;
        Ok(())
    }

    pub(super) async fn execute(&self, s: &mut Step, p: &Plan) -> R<()> {
        let sid = s.sid()?;
        let (workspace, profile) = self.runtime(sid).await?;
        if profile == qemu::CONSOLE {
            return Err(denied());
        }
        if let Some(id) = s.execution {
            let e = self
                .root
                .store()?
                .public_execution(id)
                .await
                .map_err(vm::fault)?;
            if e.sandbox_id != sid || e.id != id {
                return Err(denied());
            }
            if !e.state.is_terminal() {
                return Ok(());
            }
            let passed = e.state == ExecutionState::Succeeded && e.exit_code == Some(0);
            s.exit_code = e.exit_code;
            s.verdict = Some(passed);
            if !passed {
                s.reason = format!("Execution {:?} (exit {:?})", e.state, e.exit_code)
            }
            if e.output_truncated {
                s.note = "Command output truncated at the sandbox limit".to_owned()
            }
            if !passed && p.mode == Mode::Handoff {
                s.to(Stage::Manual)
            } else {
                s.to(Stage::Collecting)
            }
            return Ok(());
        }
        let _lock = self
            .hub
            .workspace_lock(s.workspace.unwrap_or(sid))?
            .try_lock_owned()
            .map_err(|_| busy())?;
        let mut spec = CommandSpec::new(p.argv.clone());
        spec.timeout_seconds = p.timeout_seconds;
        if let Some(w) = workspace.as_ref() {
            self.user
                .configure_command(self.hub, w, sid, &mut spec, "commands")?;
        }
        goldenhoop_core::validate_command(&spec).map_err(|_| invalid())?;
        let e: Execution = self
            .root
            .dev_member()?
            .submit(
                &format!("/v1/sandboxes/{sid}/commands"),
                &format!("workflow-{}-{}", s.id, s.attempt),
                &spec,
            )
            .await?;
        if e.sandbox_id != sid {
            return Err(denied());
        }
        s.execution = Some(e.id);
        self.event("execution", Some(e.id), &sid.to_string())
            .await?;
        Ok(())
    }

    async fn command_log(&self, s: &Step, execution: Uuid) -> R<Entry> {
        let store = self.root.store()?.clone();
        let sid = s.sid()?;
        let e = store.public_execution(execution).await.map_err(vm::fault)?;
        if e.sandbox_id != sid || !e.state.is_terminal() {
            return Err(busy());
        }
        let stream = async_stream::stream! {
            let mut after=0;
            loop{
                let Ok(events)=store.stream_execution_events(execution,after).await else{
                    yield Err(std::io::Error::other("Unable to read command log"));return
                };
                if events.is_empty(){break}
                for ev in events{
                    if ev.execution_id!=execution || ev.sequence<=after{
                        yield Err(std::io::Error::other("Execution log identity changed"));return
                    }
                    after=ev.sequence;
                    if matches!(ev.kind,EventKind::Stdout|EventKind::Stderr){
                        let Some(bytes)=ev.data["data"].as_str().and_then(|v|STANDARD.decode(v).ok()) else{
                            yield Err(std::io::Error::other("Corrupt execution log"));return
                        };
                        yield Ok(axum::body::Bytes::from(bytes))
                    }
                }
            }
        };
        let o = Origin {
            id: fingerprint_id("execution-log", s.id, &execution.to_string()),
            path: format!("results/{}/{}/execution.log", s.run, s.id),
            version: String::new(),
            commit: String::new(),
            source: Some(sid),
            run: Some(s.run),
            kind: FileKind::Result,
        };
        self.write_body(o, Body::from_stream(stream), None).await
    }

    pub(super) async fn collect(&self, s: &mut Step, p: &Plan) -> R<()> {
        let sid = s.sid()?;
        let _lock = self
            .hub
            .workspace_lock(s.workspace.unwrap_or(sid))?
            .try_lock_owned()
            .map_err(|_| busy())?;
        let mut index = s.outputs.len();
        if let Some(id) = s.execution {
            if index == 0 {
                let f = self.command_log(s, id).await?;
                s.outputs.push(f.id);
                return Ok(());
            }
            index -= 1;
        }
        if let Some(path) = p.outputs.get(index) {
            let f = self
                .collect_output(sid, path, s.run, s.id, s.attempt)
                .await?;
            s.outputs.push(f.id);
            self.event("result", Some(f.id), &s.run.to_string()).await?;
            return Ok(());
        }
        s.collection_error = false;
        s.after_results(p);
        Ok(())
    }
}

impl Step {
    fn after_input(&mut self, p: &Plan) {
        self.reason.clear();
        match p.mode {
            Mode::Deliver => self.to(Stage::Delivered),
            Mode::Manual => self.to(Stage::Manual),
            Mode::Verify => {
                self.verdict = Some(true);
                self.to(Stage::Collecting)
            }
            _ => self.to(Stage::Executing),
        }
    }
    pub(super) fn after_results(&mut self, p: &Plan) {
        if self.cancelled {
            self.finish_or_release(true);
        } else if self.verdict == Some(true) && !self.collection_error {
            self.finish_or_release(p.release_success);
        } else if self.sandbox_id.is_some() && p.hold_failure_seconds > 0 {
            self.release_at = Some(now() + p.hold_failure_seconds as i64 * 1000);
            self.to(Stage::Held)
        } else {
            self.finish_or_release(true)
        }
    }
    pub(super) fn finish_or_release(&mut self, release: bool) {
        if self.owned() && release && self.workspace.is_some() {
            self.to(Stage::Releasing)
        } else {
            self.complete()
        }
    }
    pub(super) fn complete(&mut self) {
        self.to(if self.cancelled {
            Stage::Cancelled
        } else if !self.collection_error && self.verdict == Some(true) {
            Stage::Passed
        } else {
            Stage::Failed
        });
    }
}

/// Cancellation and revocation may still clean a workflow-owned temporary
/// lease. They can never terminate an existing user-provided sandbox.
pub(super) async fn release(root: &Unified, hub: &Hub, actor: Uuid, s: &mut Step) -> R<()> {
    if !s.owned() {
        return Err(denied());
    }
    let id = s.workspace.ok_or_else(gone)?;
    let _lock = hub
        .workspace_lock(id)?
        .try_lock_owned()
        .map_err(|_| busy())?;
    let latest = hub.read(actor, id).await;
    let mut work = match latest {
        Ok(w)
            if w.settings.temporary
                && w.owner == actor
                && w.original_lease == Some(w.lease)
                && w.settings.environment == s.environment
                && s.sandbox_id.is_none_or(|sid| w.sandbox == Some(sid)) =>
        {
            Some(w)
        }
        Err(Fault(StatusCode::NOT_FOUND, _)) => None,
        _ => return Err(busy()),
    };
    if let Some(sid) = work.as_ref().and_then(|w| w.sandbox).or(s.sandbox_id) {
        let store = root.store()?;
        if store.sandbox(sid).await.map_err(vm::fault)?.sandbox.cleanup != CleanupState::Complete {
            if work.is_none() {
                return Err(busy());
            }
            hub.disconnect(sid);
            checkpoint::close(root.dev_member()?, sid).await?;
        }
        if store.sandbox(sid).await.map_err(vm::fault)?.sandbox.cleanup != CleanupState::Complete {
            return Err(busy());
        }
        s.sandbox_id = Some(sid)
    }
    if let Some(w) = work.as_mut() {
        if w.sandbox.is_some() {
            w.released();
            hub.update(w).await?
        }
        hub.remove(w).await?;
    }
    s.reclaimed = true;
    s.complete();
    Ok(())
}
