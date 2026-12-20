//! Device authorization for the single control plane. Approval delegates
//! selected actions on one logical workspace, with a separate run-level key.
use super::*;
use chrono::{Duration as Delta, Utc};
use goldenhoop_protocol::{AgentPolicy, AgentRole};
use goldenhoop_protocol::{
    AuditAction, AuditActor, AuditEvent, AuditPhase, SandboxAction, SandboxBinding,
};
use goldenhoop_store::AgentGrant;
use presets::{json_body, store_fault};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Invite {
    name: String,
    logical_id: Uuid,
    generation: u64,
    sandbox_id: Option<Uuid>,
    policy: AgentPolicy,
    hours: u32,
    replaces: Option<Uuid>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Claim {
    verifier: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Approval {
    code: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Connect {
    logical_id: Uuid,
    sandbox_id: Option<Uuid>,
    generation: Option<u64>,
    #[serde(default)]
    wake: bool,
    client: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Save {
    logical_id: Uuid,
    sandbox_id: Uuid,
    generation: u64,
    expected_version: i64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    logical_id: Uuid,
    sandbox_id: Option<Uuid>,
    generation: u64,
    #[serde(default)]
    confirm_delete: bool,
    expected_version: Option<i64>,
    policy: Option<Value>,
}

fn forbidden() -> Fault {
    Fault(
        FORBIDDEN,
        "This agent is not authorized for that project or action",
    )
}
fn stale() -> Fault {
    Fault::conflict("Sandbox generation changed. Reconnect to the original project")
}
fn check_project(w: &Workspace, b: &SandboxBinding, g: &AgentGrant) -> Result<(), Fault> {
    if w.owner != g.owner
        || w.id != g.logical_id
        || b.id != w.id
        || g.online != (w.settings.network != Network::Offline)
    {
        return Err(forbidden());
    }
    Ok(())
}
fn current(b: &SandboxBinding, g: &AgentGrant) -> bool {
    b.generation == g.generation && b.sandbox_id == g.sandbox_id
}
fn report(g: &AgentGrant, b: &SandboxBinding, w: &Workspace) -> Value {
    // A fresh process can reconcile the last automatic checkpoint after a
    // lost response. Do not share another agent's receipt or the raw key.
    let last_save = w
        .agent_save
        .as_ref()
        .filter(|(agent, sid, generation, expected, _)| {
            *agent == g.agent_id
                && Some(*sid) == b.sandbox_id
                && *generation == b.generation
                && expected.checked_add(1) == Some(w.version)
        })
        .map(|entry| &entry.4);
    json!({"last_save_key_sha256":last_save,"agent_id":g.agent_id,"key_id":g.key_id,"name":g.name,"binding":b,
           "policy":g.policy,"expires_at":g.expires_at,"version":w.version,"os":if w.settings.vm(){"windows"}else{"linux"},
           "network_revision":w.network_revision,"project_root":if w.settings.memory{"/workspace"}else{"/workspace/project"},
           "online":g.online,"runs":g.runs,"remaining_runs":(g.policy.max_runs>0).then(||g.policy.max_runs.saturating_sub(g.runs))})
}

impl Unified {
    pub(in crate::plane) async fn agent_claim(
        &self,
        req: Request<Body>,
        id: &str,
    ) -> Result<Response, Fault> {
        if req.headers().contains_key(header::AUTHORIZATION) || req.uri().query().is_some() {
            return Err(invalid());
        }
        let id = Uuid::parse_str(id).map_err(|_| invalid())?;
        let Claim { verifier } = json_body(req, 512).await?;
        if verifier.len() != 64 || !verifier.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(invalid());
        }
        let mut digest = [0; 32];
        for (i, d) in digest.iter_mut().enumerate() {
            *d = u8::from_str_radix(&verifier[2 * i..2 * i + 2], 16).map_err(|_| invalid())?;
        }
        let code = self
            .store()?
            .claim_agent_pair(id, digest)
            .await
            .map_err(store_fault)?;
        Ok((
            [(header::CACHE_CONTROL, "no-store")],
            Json(json!({"pairing_id":id,"code":code,"installation_id":self.id})),
        )
            .into_response())
    }

    async fn manage_agents(
        &self,
        hub: &Hub,
        req: Request<Body>,
        parts: &[&str],
    ) -> Result<Response, Fault> {
        if self.caller.is_some() {
            return Err(forbidden());
        }
        let store = self.store()?;
        match (req.method(), parts) {
            (&Method::GET, []) => {
                let list = store.agent_grants(self.id).await.map_err(store_fault)?;
                let items:Vec<_>=list.into_iter().map(|(grant,code,revoked)|json!({"grant":grant,"code":code,"revoked":revoked})).collect();
                Ok(Json(json!({"items":items})).into_response())
            }
            (&Method::POST, []) => {
                let input: Invite = json_body(req, 4096).await?;
                if !(1..=720).contains(&input.hours) {
                    return Err(invalid());
                }
                let w = hub.read(self.id, input.logical_id).await?;
                let b = self.resolve_binding(hub, &w).await?;
                if (b.generation, b.sandbox_id) != (input.generation, input.sandbox_id) {
                    return Err(stale());
                }
                let files = !w.settings.memory && !w.settings.temporary && !w.settings.machine;
                if w.settings.vm() && !hub.vm_image(&w.settings)?.spec.managed {
                    return Err(Fault(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "The image has no verified guest agent",
                    ));
                }
                if !input.policy.valid()
                    || (input.policy.power
                        && (!w.settings.vm() || (!w.settings.machine && !input.policy.save)))
                    || (input.policy.save && !files)
                    || (input.policy.wake && w.settings.temporary)
                    || (input.policy.network && w.settings.network != Network::Allowlist)
                    || !(b.state == "running"
                        || input.policy.wake
                            && matches!(b.state.as_str(), "stopped" | "hibernated"))
                {
                    return Err(invalid());
                }
                let now = Utc::now();
                let grant = store
                    .begin_agent_pair(AgentGrant {
                        agent_id: Uuid::nil(),
                        key_id: Uuid::nil(),
                        owner: self.id,
                        name: input.name.trim().to_owned(),
                        logical_id: w.id,
                        sandbox_id: b.sandbox_id,
                        generation: b.generation,
                        policy: input.policy,
                        online: w.settings.network != Network::Offline,
                        expires_at: now + Delta::hours(i64::from(input.hours)),
                        pair_until: now,
                        replaces: input.replaces,
                        approved_at: None,
                        last_seen: None,
                        client: None,
                        runs: 0,
                    })
                    .await
                    .map_err(store_fault)?;
                Ok((StatusCode::CREATED, Json(grant)).into_response())
            }
            (&Method::DELETE, [raw]) => {
                let id = Uuid::parse_str(raw).map_err(|_| invalid())?;
                store
                    .disconnect_agent(self.id, id)
                    .await
                    .map_err(store_fault)?;
                Ok(StatusCode::NO_CONTENT.into_response())
            }
            (&Method::POST, [raw, "approve"]) => {
                let id = Uuid::parse_str(raw).map_err(|_| invalid())?;
                let input: Approval = json_body(req, 512).await?;
                let (g, _, _) = store
                    .agent_grants(self.id)
                    .await
                    .map_err(store_fault)?
                    .into_iter()
                    .find(|(g, _, _)| g.key_id == id)
                    .ok_or_else(missing)?;
                let _guard = hub.locks[g.logical_id.as_bytes()[0] as usize % hub.locks.len()]
                    .try_lock()
                    .map_err(|_| stale())?;
                let w = hub.read(self.id, g.logical_id).await?;
                let binding = self.resolve_binding(hub, &w).await?;
                check_project(&w, &binding, &g)?;
                if !current(&binding, &g) {
                    return Err(stale());
                }
                let active = store
                    .approve_agent(id, self.id, &input.code, Uuid::new_v4())
                    .await
                    .map_err(store_fault)?;
                Ok(Json(active).into_response())
            }
            _ => Err(missing()),
        }
    }

    pub(in crate::plane) async fn agent_route(
        &self,
        controller: &Unified,
        config: &Config,
        req: Request<Body>,
        limit: Arc<Semaphore>,
        parts: &[&str],
        paired: bool,
    ) -> Result<Response, Fault> {
        let hub = config.dev.as_ref().ok_or_else(missing)?;
        if req.uri().query().is_some() {
            return Err(invalid());
        }
        if parts[1] == "agent-grants" {
            return self.manage_agents(hub, req, &parts[2..]).await;
        }
        let key = self
            .caller
            .as_ref()
            .filter(|_| paired)
            .ok_or_else(forbidden)?;
        let store = self.store()?;
        let first = store.agent_grant(key.id).await.map_err(store_fault)?;
        let _lock = hub.locks[first.logical_id.as_bytes()[0] as usize % hub.locks.len()]
            .try_lock()
            .map_err(|_| Fault::conflict("Sandbox busy. Wait for the pending operation"))?;
        let g = store.agent_grant(key.id).await.map_err(store_fault)?;
        if controller.members.len() != 1
            || controller.members[0].direct.is_none()
            || g.owner != self.id
        {
            return Err(forbidden());
        }
        let mut w = hub.read(g.owner, g.logical_id).await?;
        let mut b = controller.resolve_binding(hub, &w).await?;
        check_project(&w, &b, &g)?;
        let request_id = Uuid::new_v4();
        let action = match (req.method(), parts) {
            (&Method::POST, ["v1", "agent", "connect"]) => AuditAction::Read,
            (&Method::POST, ["v1", "agent", "save" | "delete" | "release" | "restart"]) => {
                AuditAction::Write
            }
            (&Method::PUT, ["v1", "agent", "allowlist"]) => AuditAction::Network,
            _ => return Err(missing()),
        };
        let event = AuditEvent {
            actor: AuditActor::ApiKey,
            key_id: Some(key.id),
            request_id: Some(request_id),
            target_id: Some(w.id),
            sandbox_id: b.sandbox_id,
            action,
            phase: AuditPhase::RequestStarted,
            http_status: None,
        };
        store.append_audit(&event).await.map_err(store_fault)?;
        let outcome: Result<Response, Fault> = async {
            let stopped = b.generation == g.generation
                && b.sandbox_id.is_none()
                && matches!(b.state.as_str(), "stopped" | "terminated" | "discarded");
            if parts[2] == "connect" {
                let c: Connect = json_body(req, 2048).await?;
                if c.logical_id != w.id
                    || c.client.is_empty()
                    || c.client.len() > 80
                    || c.client.chars().any(char::is_control)
                {
                    return Err(forbidden());
                }
                if c.generation.is_some_and(|n| b.generation != n)
                    || c.sandbox_id.is_some_and(|sid| b.sandbox_id != Some(sid))
                {
                    return Err(stale());
                }
                if c.wake && matches!(b.state.as_str(), "stopped" | "hibernated" | "preparing") {
                    if !g.policy.wake || c.sandbox_id.is_some() || c.generation.is_some() {
                        return Err(forbidden());
                    }
                    let verb = if b.state == "hibernated" {
                        "resume"
                    } else {
                        "open"
                    };
                    let change = SandboxAction {
                        action: verb.into(),
                        generation: b.generation,
                        sandbox_id: b.sandbox_id,
                        discard_unsaved: false,
                    };
                    controller
                        .apply_workspace_action(config, limit, hub, w, change)
                        .await?;
                    w = hub.read(g.owner, g.logical_id).await?;
                    b = controller.resolve_binding(hub, &w).await?;
                    check_project(&w, &b, &g)?;
                }
                if !(current(&b, &g) || g.policy.wake || (stopped && g.policy.delete)) {
                    return Err(stale());
                }
                let active = if b.state == "running" {
                    if !current(&b, &g) && !c.wake {
                        return Err(stale());
                    }
                    store
                        .touch_agent(&g, b.sandbox_id, b.generation, &c.client)
                        .await
                        .map_err(store_fault)?
                } else {
                    g
                };
                return Ok(Json(report(&active, &b, &w)).into_response());
            }
            if !(current(&b, &g) || (stopped && parts[2] == "delete" && g.policy.delete)) {
                return Err(stale());
            }
            if parts[2] == "save" {
                if !g.policy.save
                    || w.settings.memory
                    || w.settings.temporary
                    || w.settings.machine
                    || b.state != "running"
                {
                    return Err(forbidden());
                }
                let replay = goldenhoop_control::http::idempotency_key(req.headers())
                    .map_err(|_| invalid())?;
                let replay = digest(replay.as_bytes());
                let input: Save = json_body(req, 2048).await?;
                if input.logical_id != w.id
                    || b.sandbox_id != Some(input.sandbox_id)
                    || input.generation != b.generation
                {
                    return Err(stale());
                }
                let receipt = (
                    g.agent_id,
                    input.sandbox_id,
                    b.generation,
                    input.expected_version,
                    replay,
                );
                if w.agent_save.as_ref() != Some(&receipt)
                    || input.expected_version.checked_add(1) != Some(w.version)
                {
                    if input.expected_version != w.version
                        || w.agent_save.as_ref().is_some_and(|s| s.4 == receipt.4)
                    {
                        return Err(Fault::conflict("Workspace version changed before save"));
                    }
                    let _slot = timeout(Duration::from_secs(25), hub.copies.acquire())
                        .await
                        .map_err(|_| stale())?
                        .map_err(|_| internal())?;
                    let bytes = checkpoint::save(self.dev_member()?, input.sandbox_id).await?;
                    store.agent_grant(key.id).await.map_err(store_fault)?;
                    if !current(&controller.resolve_binding(hub, &w).await?, &g) {
                        return Err(stale());
                    }
                    w.agent_save = Some(receipt);
                    hub.commit(&mut w, bytes).await?;
                }
                return Ok(Json(report(&g, &b, &w)).into_response());
            }
            let op: Change = json_body(req, 16384).await?;
            if (op.logical_id, op.generation, op.sandbox_id) != (b.id, b.generation, b.sandbox_id) {
                return Err(stale());
            }
            if matches!(parts[2], "restart" | "release") {
                if !g.policy.power
                    || !g.policy.wake
                    || !w.settings.vm()
                    || w.settings.temporary
                    || b.state != "running"
                    || (!w.settings.machine && !g.policy.save)
                {
                    return Err(forbidden());
                }
                if op.expected_version != Some(w.version) {
                    return Err(stale());
                }
                let mut change = b.action(if parts[2] == "restart" {
                    "restart"
                } else {
                    "close"
                });
                change.discard_unsaved = false;
                return controller
                    .apply_workspace_action(config, limit, hub, w, change)
                    .await;
            }
            if parts[2] == "allowlist" && g.policy.network && g.policy.role == AgentRole::Maintainer
            {
                return hub
                    .hosts(&mut w, Method::PUT, op.policy.ok_or_else(invalid)?)
                    .await;
            }
            if parts[2] == "delete"
                && g.policy.delete
                && g.policy.role == AgentRole::Maintainer
                && op.confirm_delete
            {
                if !matches!(b.state.as_str(), "stopped" | "terminated" | "discarded") {
                    return Err(Fault::conflict("Stop the sandbox before deleting"));
                }
                return controller
                    .apply_workspace_action(
                        config,
                        limit,
                        hub,
                        w,
                        SandboxAction {
                            action: "delete".into(),
                            generation: b.generation,
                            sandbox_id: b.sandbox_id,
                            discard_unsaved: true,
                        },
                    )
                    .await;
            }
            Err(forbidden())
        }
        .await;
        let status = match &outcome {
            Ok(r) => r.status(),
            Err(e) => e.0,
        };
        store
            .append_audit(&AuditEvent {
                phase: AuditPhase::HttpReturned,
                http_status: Some(status.as_u16()),
                ..event
            })
            .await
            .map_err(store_fault)?;
        outcome
    }
}
