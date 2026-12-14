//! Reopen managed data in a fresh isolated sandbox with a pinned image.
use super::*;

#[utoipa::path(get,path="/v1/projects",operation_id="listProjects",tag="optional",
    params(("after"=Option<Uuid>,Query),("limit"=Option<u32>,Query)),
    responses((status=200,description="Projects and reserved resource time",body=ProjectPage),
        (status="default",description="Unavailable",body=ApiError)))]
pub(super) async fn list(
    State(app): State<AppState>,
    ApiQuery(q): ApiQuery<PageQuery>,
) -> Result<Json<ProjectPage>, HttpError> {
    Ok(Json(
        app.store.projects(q.after, q.limit.unwrap_or(50)).await?,
    ))
}

fn launch(id: Uuid, profile: &RuntimeProfile, s: &ProjectSpec) -> CreateSandbox {
    let mut spec = CreateSandbox::new(&profile.id, &s.image);
    spec.resources.pids = if profile.placement == Placement::Kubernetes {
        profile.max_resources.pids
    } else {
        256.min(profile.max_resources.pids)
    };
    spec.resources.cpu_millis = s.cpu_millis;
    spec.resources.memory_bytes = u64::from(s.memory_mib) << 20;
    spec.ttl_seconds = s.ttl_seconds;
    spec.volumes.push(VolumeMount {
        volume_id: id,
        mount_name: "project".into(),
        read_only: false,
    });
    spec.metadata
        .insert("goldenhoop.project".into(), id.to_string());
    spec
}

#[utoipa::path(post,path="/v1/volumes/{id}/project",operation_id="registerProject",tag="optional",
    params(("id"=Uuid,Path)),request_body=ProjectSpec,
    responses((status=200,description="Persistent project definition",body=Project),
        (status="default",description="Unavailable",body=ApiError)))]
pub(super) async fn register(
    State(app): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
    ApiJson(spec): ApiJson<ProjectSpec>,
) -> Result<Json<Project>, HttpError> {
    let volume = app.store.managed_volume(id).await?.public();
    let runtime = profile(&app, &volume.profile, Some(Capability::ManagedVolumes)).await?;
    goldenhoop_core::validate_create(&runtime, &launch(id, &runtime, &spec))?;
    Ok(Json(app.store.register_project(id, &spec).await?))
}

#[utoipa::path(post,path="/v1/volumes/{id}/open",operation_id="openProject",tag="optional",
    params(("id"=Uuid,Path),("idempotency-key"=String,Header)),
    responses((status=202,description="Compute admission, check the operation and sandbox before use",body=SandboxCreated),
        (status="default",description="Unavailable",body=ApiError)))]
pub(super) async fn open(
    State(app): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
    headers: HeaderMap,
) -> Result<(StatusCode, Json<SandboxCreated>), HttpError> {
    let item = app.store.project(id).await?;
    let runtime = profile(&app, &item.volume.profile, Some(Capability::ManagedVolumes)).await?;
    let spec = launch(id, &runtime, &item.spec);
    let key = fingerprint(&("project-open", id, idempotency_key(&headers)?))?;
    Ok((
        StatusCode::ACCEPTED,
        Json(app.store.create_sandbox(&runtime, &spec, &key).await?),
    ))
}
