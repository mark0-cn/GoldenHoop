# HTTP API index

Optional routes depend on installation settings and runtime capabilities. See [OpenAPI](../spec/domain.openapi.json) for parameters, request and response fields.

## Stable operations

| Method | Path | Operation | Request | Idempotency-Key | Success response |
| --- | --- | --- | --- | --- | --- |
| GET | /healthz | getHealth | — | — | 200 HealthStatus |
| GET | /livez | getLiveness | — | — | 204 — |
| GET | /metrics | getMetrics | — | — | 200 text/plain |
| GET | /readyz | getReadiness | — | — | 204 — |
| GET | /v1/capabilities | discoverCapabilities | — | — | 200 AgentCapabilities |
| GET | /v1/executions/{id} | getExecution | — | — | 200 Execution |
| GET | /v1/executions/{id}/events | streamExecutionEvents | — | — | 200 text/event-stream |
| GET | /v1/host-resources | getHostResources | — | — | 200 HostResources |
| GET | /v1/nodes | listClusterNodes | — | — | 200 NodeList |
| GET | /v1/operations/{id} | getOperation | — | — | 200 Operation |
| GET | /v1/profiles | listProfiles | — | — | 200 RuntimeProfile[] |
| GET | /v1/quota | getInstallationQuota | — | — | 200 InstallationQuotaStatus |
| PUT | /v1/quota | updateInstallationQuota | UpdateInstallationQuota | — | 200 InstallationQuotaStatus |
| GET | /v1/sandboxes | listSandboxes | — | — | 200 SandboxPage |
| POST | /v1/sandboxes | createSandbox | CreateSandbox | Required | 202 SandboxCreated |
| GET | /v1/sandboxes/{id} | getSandbox | — | — | 200 Sandbox |
| DELETE | /v1/sandboxes/{id} | deleteSandbox | — | Required | 202 Operation |
| POST | /v1/sandboxes/{id}/commands | createExecution | CommandSpec | Required | 202 Execution |
| GET | /v1/sandboxes/{id}/files | readFile | — | — | 200 FileData |
| PUT | /v1/sandboxes/{id}/files | writeFile | WriteFile | — | 204 — |
| POST | /v1/sandboxes/{id}/preview | previewService | PreviewRequest | — | 200 PreviewResponse |

## Optional operations

| Method | Path | Operation | Request | Idempotency-Key | Success response |
| --- | --- | --- | --- | --- | --- |
| POST | /v1/api-keys | securityIssue | CreateApiKey | — | 201 ApiKeyIssued |
| GET | /v1/api-keys/{id} | securityInspect | — | — | 200 ApiKey |
| DELETE | /v1/api-keys/{id} | securityRevoke | — | — | 200 ApiKey |
| GET | /v1/artifacts | listArtifacts | — | — | 200 ArtifactPage |
| GET | /v1/artifacts/{id} | artifact | — | — | 200 Artifact |
| DELETE | /v1/artifacts/{id} | deleteArtifact | — | Required | 202 Operation |
| GET | /v1/artifacts/{id}/content | artifactContent | — | — | 200 application/octet-stream |
| GET | /v1/audit | securityAudit | — | — | 200 AuditPage |
| GET | /v1/code-contexts | contextsList | — | — | 200 CodeContextPage |
| GET | /v1/code-contexts/{id} | contextsInspect | — | — | 200 CodeContext |
| DELETE | /v1/code-contexts/{id} | contextsClose | — | Required | 202 CodeContext |
| GET | /v1/code-contexts/{id}/events | contextsEvents | — | — | 200 text/event-stream |
| GET | /v1/code-contexts/{id}/runs | contextsRuns | — | — | 200 CodeRunPage |
| POST | /v1/code-contexts/{id}/runs | contextsStart | CodeRunSpec | Required | 202 CodeRun |
| GET | /v1/code-runs/{id} | contextsRun | — | — | 200 CodeRun |
| POST | /v1/code-runs/{id}/cancel | contextsCancel | — | — | 202 CodeRun |
| POST | /v1/executions/{id}/cancel | cancel | — | — | 202 Execution |
| GET | /v1/sandbox-batches | batchesList | — | — | 200 SandboxBatchPage |
| POST | /v1/sandbox-batches | batchesCreate | CreateSandboxBatch | Required | 202 SandboxBatch |
| GET | /v1/sandbox-batches/{id} | batchesInspect | — | — | 200 SandboxBatch |
| DELETE | /v1/sandbox-batches/{id} | batchesTerminate | — | Required | 202 SandboxBatch |
| GET | /v1/sandbox-overview | sandboxOverview | — | — | 200 SandboxOverview |
| GET | /v1/sandbox-pools | poolsList | — | — | 200 SandboxPoolPage |
| POST | /v1/sandbox-pools | poolsCreate | CreateSandboxPool | Required | 202 SandboxPool |
| GET | /v1/sandbox-pools/{id} | poolsInspect | — | — | 200 SandboxPool |
| DELETE | /v1/sandbox-pools/{id} | poolsRetire | — | Required | 202 SandboxPool |
| POST | /v1/sandbox-pools/{id}/claims | poolsClaim | — | Required | 200 SandboxPoolClaim |
| POST | /v1/sandboxes/{id}/artifacts | createArtifact | CreateArtifact | Required | 202 ArtifactCreated |
| POST | /v1/sandboxes/{id}/code-contexts | contextsCreate | CodeContextSpec | Required | 202 CodeContext |
| GET | /v1/sandboxes/{id}/credential-ca | credentialsPublicCa | — | — | 200 PublicCredentialCa |
| GET | /v1/sandboxes/{id}/credentials | credentialsList | — | — | 200 CredentialBinding[] |
| GET | /v1/sandboxes/{id}/credentials/{binding} | credentialsInspect | — | — | 200 CredentialBinding |
| PUT | /v1/sandboxes/{id}/credentials/{binding} | credentialsPut | WriteCredential | — | 202 CredentialBinding |
| DELETE | /v1/sandboxes/{id}/credentials/{binding} | credentialsRevoke | — | — | 202 CredentialBinding |
| POST | /v1/sandboxes/{id}/desktop | enrollWorkspaceDesktop | — | — | 200 WorkspaceDesktop |
| GET | /v1/sandboxes/{id}/diagnostics | diagnostics | — | — | 200 SandboxDiagnostics |
| GET | /v1/sandboxes/{id}/directories | listFiles | — | — | 200 FileInfo[] |
| DELETE | /v1/sandboxes/{id}/files | removeFile | — | — | 204 — |
| GET | /v1/sandboxes/{id}/files/content | downloadFile | — | — | 200 application/octet-stream, 206 application/octet-stream |
| PUT | /v1/sandboxes/{id}/files/content | uploadFile | application/octet-stream | — | 204 — |
| PUT | /v1/sandboxes/{id}/files/upload | uploadFilePart | application/octet-stream | — | 200 UploadProgress |
| DELETE | /v1/sandboxes/{id}/files/upload | cancelFileUpload | — | — | 204 — |
| GET | /v1/sandboxes/{id}/isolated-sessions | isolatedList | — | — | 200 SandboxPage |
| POST | /v1/sandboxes/{id}/isolated-sessions | isolatedCreate | CreateIsolatedSession | Required | 202 IsolatedSessionCreated |
| GET | /v1/sandboxes/{id}/network-policy | networkPolicyGetPolicy | — | — | 200 NetworkPolicyState |
| PUT | /v1/sandboxes/{id}/network-policy | networkPolicySetPolicy | SetNetworkPolicy | Required | 202 NetworkPolicyChanged |
| POST | /v1/sandboxes/{id}/pause | pause | — | Required | 202 Operation |
| GET | /v1/sandboxes/{id}/restoration | snapshotsRestoration | — | — | 200 SnapshotRestored |
| POST | /v1/sandboxes/{id}/resume | resume | — | Required | 202 Operation |
| GET | /v1/sandboxes/{id}/scope | isolatedScope | — | — | 200 SandboxScope |
| POST | /v1/sandboxes/{id}/sessions | sessionsCreate | SessionSpec | Required | 202 Session |
| POST | /v1/sandboxes/{id}/snapshots | snapshotsCreate | CreateSnapshot | Required | 202 SnapshotCreated |
| GET | /v1/sandboxes/{id}/template-allocation | templateAllocationsInspect | — | — | 200 TemplateAllocation |
| GET | /v1/sessions | sessionsList | — | — | 200 SessionPage |
| GET | /v1/sessions/{id} | sessionsGetSession | — | — | 200 Session |
| POST | /v1/sessions/{id}/cancel | sessionsCancelSession | — | — | 202 Execution |
| POST | /v1/sessions/{id}/controls | sessionsControl | SessionControl | — | 202 SessionControlReceipt |
| GET | /v1/sessions/{id}/controls/{sequence} | sessionsControlStatus | — | — | 200 SessionControlReceipt |
| GET | /v1/sessions/{id}/events | sessionsSessionEvents | — | — | 200 text/event-stream |
| GET | /v1/sessions/{id}/socket | sessionsSocket | — | — | 101 — |
| GET | /v1/snapshots | snapshotsList | — | — | 200 SnapshotPage |
| GET | /v1/snapshots/{id} | snapshotsInspect | — | — | 200 Snapshot |
| DELETE | /v1/snapshots/{id} | snapshotsDelete | — | Required | 202 Operation |
| POST | /v1/snapshots/{id}/restore | snapshotsRestore | RestoreSnapshot | Required | 202 SnapshotRestored |
| GET | /v1/templates | templatesList | — | — | 200 TemplatePage |
| POST | /v1/templates | templatesCreate | CreateTemplate | Required | 201 TemplateCreated |
| GET | /v1/templates/{id} | templatesInspect | — | — | 200 Template |
| DELETE | /v1/templates/{id} | templatesRetire | — | Required | 202 Operation |
| POST | /v1/templates/{id}/allocations | templateAllocationsCreate | AllocateTemplateVersion | Required | 202 TemplateAllocation |
| GET | /v1/templates/{id}/versions | templatesVersions | — | — | 200 TemplateVersionPage |
| POST | /v1/templates/{id}/versions | templatesPublish | PublishTemplateVersion | Required | 202 TemplateVersionCreated |
| GET | /v1/templates/{id}/versions/{version} | templatesVersion | — | — | 200 TemplateVersion |
| DELETE | /v1/templates/{id}/versions/{version} | templatesRetireVersion | — | Required | 202 Operation |
| GET | /v1/volumes | volumesList | — | — | 200 VolumePage |
| POST | /v1/volumes | volumesCreate | CreateVolume | Required | 202 Volume |
| GET | /v1/volumes/{id} | volumesInspect | — | — | 200 Volume |
| DELETE | /v1/volumes/{id} | volumesDelete | — | — | 202 Volume |
| GET | /v1/workspaces | listDesktopWorkspaces | — | — | 200 DesktopPage |
| GET | /v1/workspaces/{id}/desktop | getWorkspaceDesktop | — | — | 200 WorkspaceDesktop |
| GET | /v1/workspaces/{id}/desktop-state | getDesktopLifecycle | — | — | 200 DesktopLifecycleState |
| POST | /v1/workspaces/{id}/desktop/{generation}/discard | discardDesktop | — | — | 202 DesktopLifecycleState |
| POST | /v1/workspaces/{id}/desktop/{generation}/exchange | exchangeDesktopTicket | DesktopTicket | — | 204 — |
| POST | /v1/workspaces/{id}/desktop/{generation}/hibernate | hibernateDesktop | — | — | 202 DesktopLifecycleState |
| POST | /v1/workspaces/{id}/desktop/{generation}/resume | resumeDesktop | — | — | 202 DesktopLifecycleState |
| GET | /v1/workspaces/{id}/desktop/{generation}/socket | connectWorkspaceDesktop | — | — | 101 — |
| POST | /v1/workspaces/{id}/desktop/{generation}/tickets | issueDesktopTicket | — | — | 200 DesktopTicket |
