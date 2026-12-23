/** Node.js client. Use a separate, scoped token for each application. */
import { createHash, randomUUID } from "node:crypto";
import { setTimeout as sleep } from "node:timers/promises";

type Id = string;
type Json = Record<string, unknown>;
import * as Wire from "./protocol.js";
export * as Protocol from "./protocol.js";
export type Resources = Wire.ResourceLimits;
export type CreateSandbox = Wire.CreateSandbox;
export type Sandbox = Wire.Sandbox;
export type Profile = Wire.RuntimeProfile;
export type Operation = Wire.Operation;
export type Execution = Wire.Execution;
export type Command = Wire.CommandSpec;
export type Workspace = Wire.DesktopLifecycleState;
type Created = Wire.SandboxCreated;
export type EnvironmentOptions = {cpu_millis?:number; memory_bytes?:number; ttl_seconds?:number};

/** A high-level request. Only the server chooses a verified runtime and image. */
export interface LaunchSandbox {
  environment:string;
  storage?:{space:Id;inputs?:Id[];snapshot?:boolean;collect?:string[]};
  name?:string;
  desktop?:boolean;
  persistence?:"files"|"temporary"|"memory"|"machine";
  network?:"offline"|"allowlist"|"public";
  ttl_seconds?:number;
  cpu_millis?:number;
  memory_mib?:number;
  workspace_mib?:number;
  prefer_warm?:boolean;
  working_directory?:string;
  variables?:Record<string,string>;
  template_variables?:Record<string,string>;
  connections?:Record<string,Id>;
  labels?:Record<string,string>;
  startup?:string;
  allow_hosts?:string[];
  resolution?:"1024x768"|"1280x720"|"1600x900";
  idle_seconds?:number;
  retention_seconds?:number;
}
export interface AgentConnection {
  agent_id:Id;key_id:Id;name:string;binding:SandboxBinding;version:number;os?:"linux"|"windows";
  policy:{role:"viewer"|"developer"|"maintainer";save:boolean;auto_save:boolean;wake:boolean;power?:boolean;network:boolean;delete:boolean;max_runs:number};
  expires_at:string;remaining_runs:number|null;network_revision:number;project_root:"/workspace"|"/workspace/project";
}

function checkAgent(value:AgentConnection,logicalId:Id,expected?:SandboxBinding){
  check(!!value&&Number.isSafeInteger(value.version)&&value.version>=0&&["developer","viewer","maintainer"].includes(value.policy?.role)&&
    [value.policy.save,value.policy.auto_save,value.policy.wake,value.policy.network,value.policy.delete].every(v=>typeof v==="boolean")&&
    typeof value.expires_at==="string"&&/(?:Z|[+-]\d\d:\d\d)$/.test(value.expires_at)&&Date.parse(value.expires_at)>Date.now()&&
    ["/workspace","/workspace/project"].includes(value.project_root),"Invalid project receipt");
  id(value.agent_id);id(value.key_id);
  const actual=checkBinding(value.binding,logicalId);
  if(expected)check(actual.sandbox_id===expected.sandbox_id&&actual.generation===expected.generation,"Unexpected running instance");
  return value;
}

/** Live VM signals, independent of a user login or a connected browser. */
export interface VmStatus {
  machine:"starting"|"running"|"stopped"|"unknown";
  display:"disabled"|"waiting"|"verified"|"unknown";
  guest:"waiting"|"agent_ready"|"guest_agent_connected"|"unverified";
  observed_at:string|null;
}
export interface SandboxBinding {
  vm_status?:VmStatus;
  id:Id;
  sandbox_id:Id|null;
  desktop_workspace_id:Id|null;
  generation:number;
  name:string;
  environment:string;
  desktop:boolean;
  persistence:NonNullable<LaunchSandbox["persistence"]>;
  state:string;
  startup_execution:Id|null;
}
export type SandboxAction = "restart"|"open"|"display"|"save"|"close"|"hibernate"|"resume"|"abandon"|"terminate"|"delete"|"discard";
export type SandboxPreset = {id:Id;name:string;version:number;team:boolean;definition:LaunchSandbox};
export type CapacityMetric = "sandboxes"|"cpu_millis"|"memory_mib"|"pids"|"workspaces"|"archive_mib"|"versions"|
  "working_disks"|"snapshots"|"disk_mib"|"copies"|"workspace_mib"|"ttl_seconds"|"executions"|"presets"|
  "connections"|"batch"|"warm_pools"|"warm_idle"|"viewers"|"jobs"|"artifacts"|"checkpoints"|"contexts"|
  "code_runs"|"recipients"|"transfers"|"previews"|"native_templates"|"native_versions"|"revision_mib";
export type CapacityLimits=Partial<Record<CapacityMetric,number>>;
export type ResourcePolicy={global:CapacityLimits;users:Record<string,CapacityLimits>;templates:Record<string,CapacityLimits>};
export type CapacityOffer={limits:CapacityLimits;remaining:CapacityLimits;fresh:boolean;revision:number;
  defaults:{cpu_millis:number;memory_mib:number;pids:number;ttl_seconds:number};eligible_nodes:number|null;default_slots:number|null};
export type ResourcePolicyReport={installation_id:Id;revision:number;policy:ResourcePolicy;automatic:CapacityLimits;
  fresh:boolean;observation:Json|null;users:{id:Id;email:string;enabled:boolean}[];templates:{id:string;name:string}[]};
export type ProjectTeam = {id:Id; revision:number; state:"active"|"archived"|"trashed"; role:string; name:string; images?:Json[]; templates?:Json[]; abilities?:Record<string,boolean>};
export type SandboxCatalog = {space?:Id; desktop_capacity?:CapacityOffer;environments:{name:string;ready:boolean;capacity?:CapacityOffer;disk_capacity?:{working_disks:number;snapshots:number;unit_mib:number;available_mib:number;copies:number}|null;desktop:boolean;hibernate:boolean;online_resize:boolean;qemu?:boolean;title?:string;os?:"linux"|"windows";managed?:boolean;machine?:boolean;
    project_disk?:boolean;desktop_web?:boolean;network_default?:"offline"|"allowlist"|"public";
    admin_only?:boolean;assigned?:boolean;disk_tasks?:boolean;can_snapshot?:boolean;
    profile?:string;image?:string;image_version?:string|null;version_id?:string}[];
  can_create:boolean;can_network:boolean;can_public?:boolean;service_connections:boolean;allowlist:string[];max_archive_bytes:number;history:number};
export type SandboxItem = {binding:SandboxBinding;settings:Json;settings_revision:number;version:number;
  vm?:{title:string;version_id:string;image_version?:string|null;os:"linux"|"windows";managed:boolean;restricted:boolean;can_use:boolean;can_snapshot:boolean;
    desktop_web?:boolean;desktop_tools?:boolean;windows_memory?:boolean;project_mib?:number|null;
    native_count?:number;native_reserved_mib?:number}|null;
  expires_at:string|null;workspace_mib:number|null;retained_workspace_mib?:number|null;ready:boolean};
function checkBinding(row:SandboxBinding, expected?:Id):SandboxBinding {
  check(!!row && (!expected||row.id===id(expected)) && Number.isSafeInteger(row.generation)&&row.generation>=0 &&
    typeof row.environment==="string" && !!row.environment && typeof row.name==="string" && typeof row.state==="string" &&
    typeof row.desktop==="boolean" && ["temporary","files","memory","machine"].includes(row.persistence) &&
    (row.persistence!=="memory"||row.desktop) && (row.state!=="running"||!!row.sandbox_id),"Invalid sandbox binding");
  id(row.id);
  if(row.sandbox_id!==null){id(row.sandbox_id);check(row.generation>0,"Invalid run generation");}
  if(row.desktop_workspace_id!==null){id(row.desktop_workspace_id);check(row.desktop,"Unexpected desktop binding");}
  if(row.startup_execution!==null)id(row.startup_execution);
  return row;
}
function page(resource:string,after?:Id,sandbox?:Id) {
  const params=new URLSearchParams({limit:"50"});
  if (after) params.set("after",id(after));
  if (sandbox) params.set("sandbox_id",id(sandbox));
  return "v1/"+resource+"?"+params;
}
type DesktopOptions = {
  /** Claim a default desktop from this pool. The original sandbox expiry still applies. */
  poolId?: Id;
  size?: "1024x768" | "1280x720" | "1600x900";
  idleSeconds?: number; retentionSeconds?: number;
};
export const environments = ["python", "nodejs", "rust", "browser", "office",
  "ai-coding", "data-analysis", "vscode"] as const;
export function environment(name: typeof environments[number]): CreateSandbox {
  check(environments.includes(name), "Unknown environment");
  return { profile: "local-gvisor", image: "goldenhoop-env/" + name + ":1" };
}

function check(condition: unknown, message: string): asserts condition {
  if (!condition) throw new ProtocolError(message);
}
function id(value: Id) {
  check(typeof value === "string" && /^[a-f0-9]{8}(-[a-f0-9]{4}){3}-[a-f0-9]{12}$/.test(value)
    && value !== "00000000-0000-0000-0000-000000000000", "Invalid resource ID");
  return value;
}
function decode(value: string) {
  const bytes = Buffer.from(value, "base64");
  check(bytes.toString("base64") === value, "Invalid base64");
  return bytes;
}
async function poll<T>(read: () => Promise<T | undefined>, timeout: number, identity: Id): Promise<T> {
  const end = performance.now() + timeout;
  do {
    const value = await read();
    if (value !== undefined) return value;
    await sleep(250);
  } while (performance.now() < end);
  throw new WaitTimeout(identity);
}

export class ApiError extends Error {
  constructor(public readonly status: number, public readonly code: string, public readonly retryable: boolean) {
    super("GoldenHoop API " + status + " " + code);
  }
}

export class ProtocolError extends Error {}
export class TransportError extends Error {
  constructor() { super("API transport is unavailable"); }
}
/** Retry the same request with this key if its admission could not be observed. */
export class UncertainRequest extends Error {
  constructor(readonly idempotencyKey: string) {
    super("Request acceptance is unknown. Retry with the original idempotency key.");
  }
}
export class SandboxObservationError extends Error {
  constructor(readonly sandboxId:Id, readonly operationId:Id, readonly idempotencyKey:string, cause:unknown) {
    super("Sandbox " + sandboxId + " operation " + operationId + " observation failed", {cause});
  }
}
export class ObservationError extends Error {
  constructor(readonly executionId: Id, cause: unknown) {
    super("Execution " + executionId + " observation failed", {cause});
  }
}
export class WaitTimeout extends Error {
  constructor(readonly identity: Id) {
    super("Observation timed out for " + identity + ". Work may still be running.");
  }
}

async function* executionEvents(response: Response, executionId: Id, after: number) {
  check(response.body && response.headers.get("content-type")?.startsWith("text/event-stream"), "Expected SSE");
  const reader = response.body.getReader();
  const utf8 = new TextDecoder("utf8", {fatal:true});
  let pending = "";
  try {
    for (;;) {
      const chunk = await reader.read().catch(() => { throw new TransportError(); });
      if (chunk.done) return;
      pending += utf8.decode(chunk.value, {stream:true});
      const frames = pending.split(/\r?\n\r?\n/);
      pending = frames.pop()!;
      check(pending.length <= 2 * 1024 * 1024, "Event too large");
      for (const frame of frames) {
        check(frame.length <= 2 * 1024 * 1024, "Event too large");
        const lines = frame.split(/\r?\n/);
        const fields = lines.filter(line => line.startsWith("data:"));
        if (!fields.length) continue;
        const event = JSON.parse(fields.map(line => line.slice(5).trimStart()).join("\n"));
        const type = lines.find(line => line.startsWith("event:"))?.slice(6).trim();
        if (type === "error") throw new ApiError(503, event.code, event.retryable === true);
        const cursor = lines.find(line => line.startsWith("id:"))?.slice(3).trim();
        check(type === "execution" && event.execution_id === executionId && event.sequence === after + 1
          && cursor === executionId + ":" + event.sequence, "Execution event mismatch");
        after = event.sequence;
        yield event;
      }
    }
  } finally {
    await reader.cancel().catch(() => {});
  }
}

export type WorkflowTarget =
 | {kind:"sandbox";sandbox_id:Id}
 | {kind:"template";environment:string;network?:"offline"|"allowlist"|"public";allow_hosts?:string[];desktop?:boolean;cpu_millis?:number;memory_mib?:number};
export interface WorkflowPlan {
  name:string;targets:WorkflowTarget[];inputs?:Id[];outputs?:string[];destination?:string;
  mode?:"deliver"|"manual"|"verify"|"command"|"handoff";argv?:string[];timeout_seconds?:number;
  snapshot?:boolean;ttl_seconds?:number;release_success?:boolean;parallelism?:number;hold_failure_seconds?:number;
}
export interface ProjectFile {
  id:Id;space:Id;path:string;size:number;sha256:string;version:string;commit:string;
  kind:"file"|"build"|"folder"|"result";created_at:number;expires_at:number|null;
}
export interface WorkflowReport{
  run:Id;name:string;terminal:boolean;total:number;passed:number;failed:number;cancelled:number;
  steps:{id:Id;state:string;sandbox_id:Id|null;workspace:Id|null;reason:string;outputs:Id[];exit_code:number|null}[];
  inputs:ProjectFile[];diff:Json[];
}
const PROJECT_CHUNK=4*1024*1024;
export class Client {
  readonly #base: URL;
  readonly #token: string;

  constructor(endpoint: string, token: string) {
    const url = new URL(endpoint);
    check(url.protocol === "https:" || (url.protocol === "http:" &&
      ["localhost", "127.0.0.1", "[::1]"].includes(url.hostname)), "HTTPS required outside loopback");
    check(!url.username && !url.password && !url.search && !url.hash && /^[!-~]+$/.test(token),
      "Invalid endpoint or credential");
    if (!url.pathname.endsWith("/")) url.pathname += "/";
    this.#base = url;
    this.#token = token;
  }

  async #fetch(path: string, method: string, body?: unknown, key?: string, deadline?: AbortSignal,
               transfer?: {upload?: ReadableStream<Uint8Array>; resume?: {offset: number; sha256: string}}) {
    const url = new URL(path, this.#base);
    check(url.origin === this.#base.origin && url.pathname.startsWith(this.#base.pathname),
      "Invalid relative path");
    const headers = new Headers({ Authorization: "Bearer " + this.#token });
    if (body !== undefined) headers.set("Content-Type", "application/json");
    const {upload, resume} = transfer ?? {};
    if (upload) headers.set("Content-Type", "application/octet-stream");
    if (resume) {
      headers.set("Range", "bytes=" + resume.offset + "-");
      headers.set("If-Match", '"' + resume.sha256 + '"');
    }
    if (key !== undefined) {
      check(/^[!-~]{1,128}$/.test(key), "Invalid idempotency key");
      headers.set("Idempotency-Key", key);
    }
    const events = path.includes("/events?");
    if (events) headers.set("Accept", "text/event-stream");
    const longOperation=path==="v1/sandboxes/launch"||path.endsWith("/lifecycle")||path.endsWith("/clone")||path.startsWith("v1/dev-workspaces/")||path.startsWith("v1/workflow/");
    const timeout = AbortSignal.timeout(longOperation ? 430000 : path.includes("/files/content?") ? 120000 : events ? 60000 : 30000);
    const signal = deadline ? AbortSignal.any([timeout, deadline]) : timeout;
    const options: RequestInit & {duplex?: "half"} = {
      method, headers, body: upload ?? JSON.stringify(body), redirect: "error", signal,
    };
    if (upload) options.duplex = "half";
    const response = await fetch(url, options)
      .catch(() => { throw new TransportError(); });
    if (!response.ok) {
      const detail = await response.json().catch(() => ({})) as {code?: string; retryable?: boolean};
      throw new ApiError(response.status, detail.code ?? ({401:"unauthorized",403:"forbidden",404:"not_found",503:"backend_unavailable"} as Record<number,string>)[response.status] ?? "unknown", detail.retryable === true);
    }
    return response;
  }

  /** Call a relative API route. The base path and origin cannot be changed. */
  async request<T>(path: string, method = "GET", body?: unknown, key?: string, deadline?: AbortSignal): Promise<T> {
    const response = await this.#fetch(path, method, body, key, deadline);
    if (response.status === 204) return undefined as T;
    try { return await response.json() as T; }
    catch (err) {
      if (err instanceof SyntaxError) throw new ProtocolError("Invalid JSON response");
      throw new TransportError();
    }
  }
  /** Environment and network choices reflect the authenticated installation. */
  async resourcePolicy(){
    const value=await this.request<ResourcePolicyReport>("v1/resource-policy");
    id(value.installation_id);
    check(Number.isSafeInteger(value.revision)&&value.revision>=0&&!!value.policy,"Invalid policy response");
    return value;
  }
  async updateResourcePolicy(installation:Id,expected:number,policy:ResourcePolicy){
    check(Number.isSafeInteger(expected)&&expected>=0&&Number.isSafeInteger(expected+1),"Invalid policy revision");
    const value=await this.request<ResourcePolicyReport>("v1/resource-policy","PUT",{installation_id:id(installation),expected_revision:expected,policy});
    check(value.installation_id===installation&&value.revision===expected+1&&!!value.policy,"Unconfirmed resource policy");
    return value;
  }
  sandboxCatalog(){return this.request<SandboxCatalog>("v1/sandboxes/catalog");}
  async projectSpaces(){
    const home=await this.request<{personal:Id;spaces:{id:Id;name:string;role:string}[];chunk_bytes:number;max_file_bytes:number}>("v1/workflow");
    check(Array.isArray(home.spaces)&&home.chunk_bytes===PROJECT_CHUNK,"Invalid project service");
    return home;
  }
  async projectTeam(space:Id){
    const v=await this.request<ProjectTeam>("v1/workflow/"+id(space)+"/team");
    check(v.id===space&&Number.isSafeInteger(v.revision)&&v.revision>=0,"Invalid team identity");
    return v;
  }
  async projectCatalog(space:Id){
    const v=await this.request<SandboxCatalog>("v1/sandboxes/catalog?space="+id(space));
    check(v.space===space&&Array.isArray(v.environments),"Invalid project catalog");
    return v;
  }
  async teamChange(space:Id,revision:number,change:Json,key:string){
    check(!!key&&Number.isSafeInteger(revision)&&revision>=0&&typeof change.action==="string","Invalid team change");
    const v=await this.request<Json & {space:Id;revision:number}>("v1/workflow/"+id(space)+"/team","POST",{revision,change},key);
    check(v.space===space&&v.revision===revision+1,"Invalid project revision");
    return v;
  }
  async testSubmit(space:Id,planId:Id,assignee:Id,key:string,inputs?:Id[]){
    const v=await this.workflow<{run:Id;awaiting:boolean;assignee:Id}>(space,"test_submit",
      {plan_id:id(planId),assignee:id(assignee),inputs:inputs?.map(v=>id(v))},key);
    id(v.run);
    check(v.assignee===assignee&&v.awaiting===true,"Invalid test assignment");
    return v;
  }
  /** One reviewed action. Reuse the same key after interrupted submissions. */
  workflow<T=Json>(space:Id,action:string,options:Json={},key?:string){
    check(!!key||["storage_list","test_results","history"].includes(action),"Workflow writes require a request key");
    return this.request<T>("v1/workflow/"+id(space),"POST",{...options,action},key);
  }
  async storageList(space:Id,after?:Id){
    const result=await this.workflow<{space:Id;items:ProjectFile[];next:Id|null;plans:Json[];runs:Json[]}>(space,"storage_list",{after});
    check(result.space===space&&Array.isArray(result.items),"Invalid storage page");
    return result;
  }
  async storageUpload(space:Id,path:string,data:Uint8Array,key:string,version="",commit=""){
    check(key.length>0&&key.length<=118,"Invalid project upload key");
    const sum=(v:Uint8Array)=>createHash("sha256").update(v).digest("hex");
    const sha256=sum(data),chunks:string[]=[];
    for(let i=0;i<data.length;i+=PROJECT_CHUNK)chunks.push(sum(data.subarray(i,i+PROJECT_CHUNK)));
    const {upload,missing}=await this.workflow<{upload:Id;missing:number[]}>(space,"upload_start",{spec:{path,size:data.length,sha256,chunks,version,commit}},key);
    id(upload);check(Array.isArray(missing),"Missing upload manifest");
    let previous=-1;
    for(const i of missing){
      check(Number.isSafeInteger(i)&&i>previous&&i<chunks.length,"Invalid upload chunk");
      previous=i;
      const part=data.slice(i*PROJECT_CHUNK,(i+1)*PROJECT_CHUNK);
      const stream=new ReadableStream<Uint8Array>({start(c){c.enqueue(part);c.close()}});
      const r=await this.#fetch("v1/workflow/"+id(space)+"/uploads/"+id(upload)+"/"+i,"PUT",undefined,undefined,undefined,{upload:stream});
      check(r.status===204,"Upload was not acknowledged");
    }
    const f=await this.workflow<ProjectFile>(space,"upload_finish",{upload},key+"-commit");
    check(f.id===upload&&f.space===space&&f.size===data.length&&f.sha256===sha256,"Upload verification failed");
    return f;
  }
  async storageDownload(file:ProjectFile,max=256*1024*1024){
    check(Number.isSafeInteger(file.size)&&file.size>=0&&file.size<=max,"Project file exceeds download budget");
    const r=await this.#fetch("v1/workflow/"+id(file.space)+"/files/"+id(file.id),"GET");
    const body=r.body?.getReader();check(!!body,"Missing project body");
    const data=new Uint8Array(file.size);
    let n=0;
    try{
      for(;;){
        const value=await body.read();if(value.done)break;
        check(n+value.value.length<=file.size,"Extra project data");
        data.set(value.value,n);n+=value.value.length;
      }
    }finally{await body.cancel().catch(()=>{})}
    check(n===file.size&&createHash("sha256").update(data).digest("hex")===file.sha256,"Project download verification failed");
    return data;
  }
  storageImport(space:Id,sandbox:Id,path:string,saveAs:string,key:string){
    return this.workflow<ProjectFile>(space,"storage_import",{sandbox_id:id(sandbox),path,save_as:saveAs},key);
  }
  storageDistribute(space:Id,plan:WorkflowPlan,key:string){return this.workflow<{run:Id}>(space,"storage_distribute",{plan},key)}
  artifactPublish(space:Id,file:Id,path:string,version:string,key:string,commit=""){
    return this.workflow<ProjectFile>(space,"artifact_publish",{file:id(file),path,version,commit},key);
  }
  testPlanCreate(space:Id,plan:WorkflowPlan,key:string){return this.workflow<{plan_id:Id}>(space,"test_plan_create",{plan},key)}
  testRun(space:Id,planId:Id,key:string,inputs?:Id[]){return this.workflow<{run:Id}>(space,"test_run",{plan_id:id(planId),inputs},key)}
  testRetryFailed(space:Id,run:Id,key:string){return this.workflow<{run:Id}>(space,"test_retry_failed",{run:id(run)},key)}
  async testResults(space:Id,run:Id,compare?:Id){
    const report=await this.workflow<WorkflowReport>(space,"test_results",{run:id(run),compare});
    check(report.run===run&&typeof report.terminal==="boolean"&&Array.isArray(report.steps),"Invalid test report");
    return report;
  }
  async sandboxInventory(){
    const data=await this.request<{items:SandboxItem[]}>("v1/sandbox-inventory");
    check(Array.isArray(data?.items),"Missing sandbox inventory");
    const seen=new Set<string>();
    for(const row of data.items){
      const b=checkBinding(row.binding);
      check(!seen.has(b.id),"Duplicate sandbox binding");
      seen.add(b.id);
    }
    return data;
  }
  /** Keep key for the whole launch attempt. A replay does not start another sandbox. */
  async launchSandbox(spec:LaunchSandbox,key:string){
    check(typeof key==="string" && key.length>0,"A stable launch key is required");
    const b=checkBinding(await this.request<SandboxBinding>("v1/sandboxes/launch","POST",spec,key));
    check(b.environment===spec.environment && b.persistence===(spec.persistence??"temporary") &&
          (!spec.name||spec.name===b.name) && (!spec.desktop||b.desktop),"Unexpected launch result");
    return b;
  }
  /** Pin one published image version. The server checks current capabilities. */
  async launchQemu(versionId:Id,options:Omit<LaunchSandbox,"environment">,key:string){
    check(!!key&&(options.persistence!=="memory"||options.desktop===true),"QEMU needs a key and hibernation requires a desktop");
    return this.launchSandbox({...options,environment:"qemu-"+id(versionId).replaceAll("-","").toLowerCase()},key);
  }
  /** An explicit wake can follow a new run only under a project grant. */
  async agentConnect(logicalId:Id,options:{wake?:boolean;expected?:SandboxBinding}={}){
    const {expected,wake=false}=options;
    if(expected){checkBinding(expected,logicalId);check(!wake,"Pinned run cannot follow a replacement");}
    const input={logical_id:id(logicalId),client:"typescript",wake,generation:expected?.generation,sandbox_id:expected?.sandbox_id};
    return checkAgent(await this.request<AgentConnection>("v1/agent/connect","POST",input,undefined,AbortSignal.timeout(430000)),logicalId,expected);
  }
  /** Retry a lost reply with the original receipt and request key. */
  async agentSave(current:AgentConnection,key:string){
    const b=checkBinding(current.binding);
    checkAgent(current,b.id);
    check(!!key&&current.policy.save&&b.state==="running","Save requires a running project, grant and request key");
    const body={logical_id:b.id,sandbox_id:b.sandbox_id,generation:b.generation,expected_version:current.version};
    const value=checkAgent(await this.request<AgentConnection>("v1/agent/save","POST",body,key,AbortSignal.timeout(430000)),b.id,b);
    check(value.agent_id===current.agent_id&&value.key_id===current.key_id&&value.version===current.version+1,"Unexpected saved project");
    return value;
  }
  async sandboxBinding(logicalId:Id){
    return checkBinding(await this.request<SandboxBinding>("v1/sandboxes/"+id(logicalId)+"/binding"),logicalId);
  }
  /** Poll sandboxBinding during asynchronous transitions. Never retarget a stale write. */
  async sandboxAction(current:SandboxBinding,action:SandboxAction,discardUnsaved=false){
    const b=checkBinding(current);
    const destructive=["abandon","delete","terminate","discard"].includes(action);
    check(!destructive||discardUnsaved===true,"Explicit discard confirmation required");
    const result=await this.request<SandboxBinding|undefined>("v1/sandboxes/"+b.id+"/lifecycle","POST",
      {action,generation:b.generation,sandbox_id:b.sandbox_id,discard_unsaved:discardUnsaved});
    if(result===undefined&&destructive&&(action!=="discard"||
       (b.state==="hibernated"&&b.sandbox_id===null&&b.environment.startsWith("qemu-"))))return undefined;
    check(result!==undefined,"Missing sandbox transition");
    checkBinding(result,b.id);
    check(result.generation>b.generation||(result.generation===b.generation &&
          (!result.sandbox_id||!b.sandbox_id||b.sandbox_id===result.sandbox_id)),"Unexpected sandbox generation");
    return result;
  }
  async setSandboxVariables(current:SandboxBinding,variables:Record<string,string>,expectedRevision:number,connections?:Record<string,Id>){
    const b=checkBinding(current);
    const result=await this.request<{id:Id;generation:number;sandbox_id:Id|null;settings_revision:number;
      variables:Record<string,string>;connections:Record<string,Id>}>("v1/sandboxes/"+b.id+"/variables","PUT",
      {generation:b.generation,sandbox_id:b.sandbox_id,expected_revision:expectedRevision,variables,connections});
    check(result.id===b.id && result.generation===b.generation && result.sandbox_id===b.sandbox_id &&
          [expectedRevision,expectedRevision+1].includes(result.settings_revision) &&
          Object.keys(result.variables??{}).length===Object.keys(variables).length &&
          Object.entries(variables).every(([name,value])=>result.variables[name]===value),"Variable update mismatch");
    return result;
  }
  async sandboxVersions(logicalId:Id){
    const page=await this.request<{id:Id;version:number;items:{version:number;sha256:string;created_at:string;bytes:number}[]}>("v1/sandboxes/"+id(logicalId)+"/versions");
    check(page?.id===logicalId&&Array.isArray(page.items),"Missing file version history");
    return page;
  }
  /** Create an independent stopped file copy without service credentials or network access. */
  async cloneSandbox(logicalId:Id,name:string,revision:{version:number;sha256:string},key:string){
    check(typeof key==="string"&&key.length>0&&Number.isSafeInteger(revision.version)&&revision.version>0,"Expected version and stable key");
    const target=checkBinding(await this.request<SandboxBinding>("v1/sandboxes/"+id(logicalId)+"/clone","POST",
      {name,version:revision.version,sha256:revision.sha256},key));
    check(target.id!==logicalId&&target.persistence==="files"&&target.name===name,"Unexpected sandbox copy");
    return target;
  }
  sandboxPresets(presetId?:Id){
    return this.request<{items:SandboxPreset[];can_publish:boolean;can_publish_team:boolean}>("v1/sandbox-presets"+(presetId===undefined?"":"/"+id(presetId)));
  }
  async publishSandboxPreset(presetId:Id,spec:{name:string;team:boolean;expected_version:number;definition:LaunchSandbox}){
    const saved=await this.request<SandboxPreset>("v1/sandbox-presets/"+id(presetId),"PUT",spec);
    check(saved.id===presetId&&saved.version===spec.expected_version+1&&saved.team===spec.team&&saved.name===spec.name,"Preset mismatch");
    return saved;
  }
  removeSandboxPreset(presetId:Id,version:number){
    check(Number.isSafeInteger(version)&&version>0,"Invalid preset version");
    return this.request<void>("v1/sandbox-presets/"+id(presetId)+"/"+version,"DELETE");
  }
  sandboxConnections(){
    return this.request<{configured:boolean;items:{id:Id;name:string;host:string;prefix:string;methods:string[]}[]}>("v1/sandbox-connections");
  }

  profiles() { return this.request<Profile[]>("v1/profiles"); }
  projects(after?:Id) {return this.request<Wire.ProjectPage>("v1/projects?limit=50"+(after?"&after="+id(after):""));}
  async registerProject(volume:Id,spec:Wire.ProjectSpec) {
    const info=await this.request<Wire.Project>("v1/volumes/"+id(volume)+"/project","POST",spec);
    check(info.id===volume,"Project volume mismatch");
    return info;
  }
  async openProject(volume:Id,key:string) {
    const receipt=await this.#submit<Created>("v1/volumes/"+id(volume)+"/open","POST",undefined,key);
    check(receipt.sandbox.metadata?.["goldenhoop.project"]===volume && receipt.operation.resource_id===receipt.sandbox.id,"Project receipt mismatch");
    return receipt;
  }
  jobs(sandbox?:Id,after?:Id) {
    const prefix=sandbox?"sandboxes/"+id(sandbox)+"/jobs":"jobs";
    return this.request<Wire.JobPage>("v1/"+prefix+"?limit=50"+(after?"&after="+id(after):""));
  }
  async submitJob(sandbox:Id,spec:Wire.JobSpec,key:string) {
    const job=await this.#submit<Wire.Job>("v1/sandboxes/"+id(sandbox)+"/jobs","POST",spec,key);
    check(job.sandbox_id===sandbox,"Job target mismatch");
    id(job.id);
    return job;
  }
  async controlJob(sandbox:Id,job:Id,change:Wire.JobControl,key:string) {
    const result=await this.#submit<Wire.Job>("v1/sandboxes/"+id(sandbox)+"/jobs/"+id(job),"POST",change,key);
    check(result.sandbox_id===sandbox&&result.id===job,"Job target mismatch");
    return result;
  }
  jobCommand(sandbox:Id,job:Id) {
    return this.request<Wire.CommandSpec>("v1/sandboxes/"+id(sandbox)+"/jobs/"+id(job));
  }
  /** Observe the current tmpfs or request growth in MiB. Poll without a target until the node confirms it. */
  async developmentCapacity(workspace:Id,sandbox:Id,workspaceMiB?:number) {
    if(workspaceMiB!==undefined)check(Number.isInteger(workspaceMiB)&&workspaceMiB>=1&&workspaceMiB<=262144,"Invalid workspace capacity");
    const state=await this.request<Wire.WorkspaceCapacity>("v1/dev-workspaces/"+id(workspace)+"/resize","POST",
      {sandbox_id:id(sandbox),workspace_mib:workspaceMiB});
    check(state.sandbox_id===sandbox && state.workspace_mib>0 && state.workspace_mib<=state.requested_mib &&
      state.requested_mib<=state.maximum_mib && state.maximum_mib<=262144 &&
      (workspaceMiB===undefined||workspaceMiB===state.requested_mib),"Workspace measurement mismatch");
    return state;
  }
  openInteractivePreview(sandbox:Id,port:number,ttlSeconds=600) {
    return this.request<Wire.InteractivePreview>("v1/sandboxes/"+id(sandbox)+"/interactive-previews","POST",{port,ttl_seconds:ttlSeconds});
  }
  interactivePreviews(sandbox:Id) {
    return this.request<Wire.PreviewAccess[]>("v1/sandboxes/"+id(sandbox)+"/interactive-previews");
  }
  closeInteractivePreview(sandbox:Id,link:Id) {
    return this.request<void>("v1/sandboxes/"+id(sandbox)+"/interactive-previews/"+id(link),"DELETE");
  }
  async forkMemory(snapshot:Id,key:string,options:Wire.ForkMemorySnapshot) {
    check(options.acknowledge_private_state===true,"Memory copies inherit private application state");
    const result=await this.#submit<Wire.SnapshotRestored>("v1/snapshots/"+id(snapshot)+"/fork","POST",options,key);
    check(result.snapshot_id===snapshot && id(result.sandbox.id)===result.operation.resource_id,"Memory fork identity mismatch");
    return result;
  }
  previewLink(sandbox:Id,port:number,ttlSeconds=600) {
    return this.request<Wire.PreviewLink>("v1/sandboxes/"+id(sandbox)+"/preview-links","POST",{port,ttl_seconds:ttlSeconds});
  }
  revokePreview(sandbox:Id,link:Id) {
    return this.request<void>("v1/sandboxes/"+id(sandbox)+"/preview-links/"+id(link),"DELETE");
  }
  /** Read the caller's grant and current catalog without allocating anything. */
  async capabilities() {
    const report=await this.request<Wire.AgentCapabilities>("v1/capabilities");
    check(report.schema_version===1 && Array.isArray(report.environments) && Array.isArray(report.actions) &&
      Array.isArray(report.runtimes) && Array.isArray(report.permissions),"Unsupported discovery contract");
    id(report.installation_id);
    return report;
  }

  /** Wait for an environment chosen by the server. A retry must reuse name, options and key. */
  async createEnvironment(name:string, key:string, options:EnvironmentOptions={}) {
    const receipt=await this.#admitEnvironment(name,key,options);
    return this.#observeEnvironment(receipt,key);
  }

  async #admitEnvironment(name:string,key:string,options:EnvironmentOptions) {
    check(/^[a-z0-9-]{1,64}$/.test(name), "Invalid environment name");
    for (const [field,n] of Object.entries(options)) {
      check(["cpu_millis","memory_bytes","ttl_seconds"].includes(field) && Number.isSafeInteger(n) && n>0,
        "Invalid environment override");
    }
    const result=await this.#submit<Created>("v1/environments/"+name+"/sandboxes","POST",options,key);
    const box=result.sandbox;
    check(["local-gvisor","kubernetes-gvisor"].includes(box.profile) && !!box.image &&
      (options.cpu_millis===undefined || options.cpu_millis===box.resources.cpu_millis) &&
      (options.memory_bytes===undefined || options.memory_bytes===box.resources.memory_bytes),"Environment receipt mismatch");
    check(id(box.id)===result.operation.resource_id, "Creation target mismatch");
    id(result.operation.id);
    return result;
  }

  async #observeEnvironment(receipt:Created,key:string) {
    const box=receipt.sandbox;
    try { return await this.#running(receipt,{profile:box.profile,image:box.image}); }
    catch (cause) { throw new SandboxObservationError(box.id,receipt.operation.id,key,cause); }
  }

  /** A private request key owns this temporary instance even if observation fails. */
  async withEnvironment<T>(name:string, run:(sandbox:Sandbox)=>Promise<T>, options:EnvironmentOptions={}) {
    const key=randomUUID();
    const receipt=await this.#admitEnvironment(name,key,options);
    let original:unknown;
    let failed=false;
    try { return await run(await this.#observeEnvironment(receipt,key)); }
    catch (error) { failed=true; original=error; throw error; }
    finally {
      try { await this.terminate(receipt.sandbox.id,randomUUID()); }
      catch (cleanup) {
        throw new AggregateError(failed?[original,cleanup]:[cleanup],
          "Cleanup unconfirmed for sandbox "+receipt.sandbox.id+" (operation "+receipt.operation.id+")");
      }
    }
  }

  list(after?:Id) {return this.request<Wire.SandboxPage>(page("sandboxes",after));}
  desktops(after?:Id) {return this.request<Wire.DesktopPage>(page("workspaces",after));}
  nodes() {return this.request<Wire.NodeList>("v1/nodes");}
  overview() {return this.request<{quota:Json;pools:Wire.InstallationQuotaStatus[];observations:Wire.HostResources[]}>("v1/overview");}
  quota() {return this.request<Wire.InstallationQuotaStatus|{aggregate:true;limits:Json;available:Json;used:Json}>("v1/quota");}
  activity(before?:string) {return this.request<{items:Wire.AuditRecord[];next_before:string|null}>("v1/activity"+(before?"?before="+encodeURIComponent(before):""));}
  async environmentBatch(name:string,replicas:number,key:string) {
    check(/^[a-z0-9-]{1,64}$/.test(name) && Number.isInteger(replicas) && replicas>=1 && replicas<=256, "Invalid environment or replicas");
    const batch=await this.#submit<Wire.SandboxBatch>("v1/environments/"+name+"/sandbox-batches","POST",{replicas},key);
    check(batch.members.length===replicas && batch.members.every(m=>m.sandbox.id===m.create_operation.resource_id),"Batch identity mismatch");
    return batch;
  }
  async environmentPool(name:string,replicas:number,key:string) {
    check(/^[a-z0-9-]{1,64}$/.test(name) && Number.isInteger(replicas) && replicas>=1 && replicas<=128,"Invalid environment or replicas");
    const pool=await this.#submit<Wire.SandboxPool>("v1/environments/"+name+"/sandbox-pools","POST",{replicas},key);
    check(pool.spec.idle_replicas===replicas,"Pool size mismatch");
    return pool;
  }
  createBatch(request:Wire.CreateSandboxBatch,key:string) {
    return this.#submit<Wire.SandboxBatch>(request.replicas>16?"v1/workbench/sandbox-batches":"v1/sandbox-batches","POST",request,key);
  }
  batches(after?:Id) {return this.request<Wire.SandboxBatchPage>(page("sandbox-batches",after));}
  batch(batch:Id) {return this.request<Wire.SandboxBatch>("v1/sandbox-batches/"+id(batch));}
  terminateBatch(batch:Id,key:string) {return this.#submit<Wire.SandboxBatch>("v1/sandbox-batches/"+id(batch),"DELETE",undefined,key);}
  pools(after?:Id) {return this.request<Wire.SandboxPoolPage>(page("sandbox-pools",after));}
  pool(pool:Id) {return this.request<Wire.SandboxPool>("v1/sandbox-pools/"+id(pool));}
  createPool(request:Wire.CreateSandboxPool,key:string) {return this.#submit<Wire.SandboxPool>(request.idle_replicas>8?"v1/workbench/sandbox-pools":"v1/sandbox-pools","POST",request,key);}
  claimPool(pool:Id,key:string) {return this.#submit<Wire.SandboxPoolClaim>("v1/sandbox-pools/"+id(pool)+"/claims","POST",undefined,key);}
  retirePool(pool:Id,key:string) {return this.#submit<Wire.SandboxPool>("v1/sandbox-pools/"+id(pool),"DELETE",undefined,key);}

  async createSession(sandbox:Id,spec:Wire.SessionSpec,key:string) {
    const session=await this.#submit<Wire.Session>("v1/sandboxes/"+id(sandbox)+"/sessions","POST",spec,key);
    check(session.execution.sandbox_id===sandbox,"Session owner mismatch");
    id(session.execution.id);
    return session;
  }
  session(session:Id) {return this.request<Wire.Session>("v1/sessions/"+id(session));}
  sessions(sandbox:Id,after?:Id) {return this.request<Wire.SessionPage>(page("sessions",after,sandbox));}
  async sessionControl(session:Id, control:Wire.SessionControl) {
    const value=await this.request<Wire.SessionControlReceipt>("v1/sessions/"+id(session)+"/controls","POST",control);
    check(value.sequence===control.sequence && value.execution_id===session,"Session delivery identity mismatch");
    return value;
  }
  sessionControlStatus(session:Id,sequence:number) {
    check(Number.isSafeInteger(sequence) && sequence>0,"Invalid control sequence");
    return this.request<Wire.SessionControlReceipt>("v1/sessions/"+id(session)+"/controls/"+sequence);
  }
  async *sessionEvents(session:Id,after=0,signal?:AbortSignal) {
    check(Number.isSafeInteger(after) && after>=0,"Invalid session cursor");
    const res=await this.#fetch("v1/sessions/"+id(session)+"/events?after="+after,"GET",undefined,undefined,signal);
    yield* executionEvents(res,session,after);
  }
  cancelSession(session:Id) {return this.request<Wire.Execution>("v1/sessions/"+id(session)+"/cancel","POST");}
  createCodeContext(sandbox:Id,spec:Wire.CodeContextSpec,key:string) {
    return this.#submit<Wire.CodeContext>("v1/sandboxes/"+id(sandbox)+"/code-contexts","POST",spec,key);
  }
  codeContexts(sandbox:Id,after?:Id) {return this.request<Wire.CodeContextPage>(page("code-contexts",after,sandbox));}
  codeContext(context:Id) {return this.request<Wire.CodeContext>("v1/code-contexts/"+id(context));}
  startCode(context:Id,spec:Wire.CodeRunSpec,key:string) {
    return this.#submit<Wire.CodeRun>("v1/code-contexts/"+id(context)+"/runs","POST",spec,key);
  }
  codeRun(run:Id) {return this.request<Wire.CodeRun>("v1/code-runs/"+id(run));}
  cancelCode(run:Id) {return this.request<Wire.CodeRun>("v1/code-runs/"+id(run)+"/cancel","POST");}
  closeCodeContext(context:Id,key:string) {return this.#submit<Wire.CodeContext>("v1/code-contexts/"+id(context),"DELETE",undefined,key);}
  createVolume(spec:Wire.CreateVolume,key:string) {return this.#submit<Wire.Volume>("v1/volumes","POST",spec,key);}
  volume(volume:Id) {return this.request<Wire.Volume>("v1/volumes/"+id(volume));}
  volumes(after?:Id) {return this.request<Wire.VolumePage>(page("volumes",after));}
  deleteVolume(volume:Id) {return this.request<Wire.Volume>("v1/volumes/"+id(volume),"DELETE");}
  createSnapshot(sandbox:Id,spec:Wire.CreateSnapshot,key:string) {
    return this.#submit<Wire.SnapshotCreated>("v1/sandboxes/"+id(sandbox)+"/snapshots","POST",spec,key);
  }
  snapshots(after?:Id) {return this.request<Wire.SnapshotPage>(page("snapshots",after));}
  snapshot(snapshot:Id) {return this.request<Wire.Snapshot>("v1/snapshots/"+id(snapshot));}
  deleteSnapshot(snapshot:Id,key:string) {return this.#submit<Operation>("v1/snapshots/"+id(snapshot),"DELETE",undefined,key);}
  templates(after?:Id) {return this.request<Wire.TemplatePage>(page("templates",after));}
  createTemplate(spec:Wire.CreateTemplate,key:string) {return this.#submit<Wire.TemplateCreated>("v1/templates","POST",spec,key);}
  publishTemplate(template:Id,spec:Wire.PublishTemplateVersion,key:string) {
    return this.#submit<Wire.TemplateVersionCreated>("v1/templates/"+id(template)+"/versions","POST",spec,key);
  }
  allocateTemplate(template:Id,spec:Wire.AllocateTemplateVersion,key:string) {
    return this.#submit<Wire.TemplateAllocation>("v1/templates/"+id(template)+"/allocations","POST",spec,key);
  }
  artifacts(sandbox:Id,after?:Id) {return this.request<Wire.ArtifactPage>(page("artifacts",after,sandbox));}
  artifact(artifact:Id) {return this.request<Wire.Artifact>("v1/artifacts/"+id(artifact));}
  createArtifact(sandbox:Id,spec:Wire.CreateArtifact,key:string) {
    return this.#submit<Wire.ArtifactCreated>("v1/sandboxes/"+id(sandbox)+"/artifacts","POST",spec,key);
  }
  networkPolicy(sandbox:Id) {return this.request<Wire.NetworkPolicyState>("v1/sandboxes/"+id(sandbox)+"/network-policy");}
  setNetworkPolicy(sandbox:Id,spec:Wire.SetNetworkPolicy,key:string) {
    return this.request<Wire.NetworkPolicyChanged>("v1/sandboxes/"+id(sandbox)+"/network-policy","PUT",spec,key);
  }
  issueApiKey(spec:Wire.CreateApiKey) {return this.request<Wire.ApiKeyIssued>("v1/api-keys","POST",spec);}
  apiKey(key:Id) {return this.request<Wire.ApiKey>("v1/api-keys/"+id(key));}
  revokeApiKey(key:Id) {return this.request<Wire.ApiKey>("v1/api-keys/"+id(key),"DELETE");}

  async previewPorts(sandbox: Id) {
    const value = await this.request<{kind:string;ports:number[]}>(
      "v1/sandboxes/"+id(sandbox)+"/preview","POST",{action:"ports"});
    check(value.kind === "ports" && Array.isArray(value.ports) &&
      value.ports.every(p => Number.isInteger(p) && p >= 1024 && p <= 65535), "Invalid port inventory");
    return value.ports;
  }
  async sandbox(sandbox: Id) {
    const value = await this.request<Sandbox>("v1/sandboxes/" + id(sandbox));
    check(value.id === sandbox, "Sandbox identity mismatch");
    return value;
  }
  async waitOperation(operation: Operation, timeoutMs = 180000) {
    return poll(async () => {
      const result = await this.request<Operation>("v1/operations/" + id(operation.id));
      check(result.id === operation.id && result.resource_id === operation.resource_id, "Operation mismatch");
      if (result.state === "succeeded") return result;
      check(["pending", "running"].includes(result.state), "Operation " + operation.id + " " + result.state);
    }, timeoutMs, operation.id);
  }
  async #running(created: Created, spec: CreateSandbox) {
    const sid = id(created.sandbox.id);
    check(created.operation.resource_id === sid, "Creation target mismatch");
    await this.waitOperation(created.operation);
    const box = await this.sandbox(sid);
    check(box.state === "running" && box.desired_state === "running" &&
      box.profile === spec.profile && box.image === spec.image, "Unexpected creation result for " + sid);
    return box;
  }
  async create(spec: CreateSandbox, key: string) {
    const created = await this.#submit<Created>("v1/sandboxes", "POST", spec, key);
    return this.#running(created, spec);
  }
  async terminate(sandbox: Id, key: string) {
    const op = await this.#submit<Operation>("v1/sandboxes/" + id(sandbox), "DELETE", undefined, key);
    check(op.resource_id === sandbox, "Termination target mismatch");
    await this.waitOperation(op);
    const result = await this.sandbox(sandbox);
    check(result.cleanup === "complete" && ["terminated", "failed"].includes(result.state),
      "Cleanup unconfirmed for " + sandbox);
    return result;
  }
  async fork(snapshot: Id, target: CreateSandbox, key: string) {
    const path = "v1/snapshots/" + id(snapshot);
    const source = await this.request<{id:Id;kind:string;state:string;source_sandbox_id:Id}>(path);
    check(source.id === snapshot && source.kind === "rootfs" && source.state === "ready",
      "Fork requires a ready rootfs snapshot");
    const result = await this.#submit<Wire.SnapshotRestored>(path+"/restore", "POST", {target}, key);
    check(result.snapshot_id === snapshot && result.sandbox.id !== source.source_sandbox_id,
      "Fork target mismatch");
    return this.#running(result, target);
  }
  #uploadRoute(sandbox: Id, path: string, bytes: Uint8Array, uploadId: Id) {
    check(bytes.byteLength <= 16777216, "File exceeds upload limit");
    const sha256 = createHash("sha256").update(bytes).digest("hex");
    const query = new URLSearchParams({path, upload_id: id(uploadId), size: String(bytes.byteLength), sha256});
    return {route: "v1/sandboxes/" + id(sandbox) + "/files/upload?", query, sha256};
  }

  /** Resume with the same UUID and source. Only a verified complete receipt succeeds. */
  async uploadResumable(sandbox: Id, path: string, bytes: Uint8Array, uploadId: Id) {
    const {route, query, sha256} = this.#uploadRoute(sandbox, path, bytes, uploadId);
    let offset = 0;
    let probe = true;
    const hash = createHash("sha256");
    for (;;) {
      const end = probe ? 0 : Math.min(offset + 1048576, bytes.byteLength);
      if (!probe) {
        query.set("offset", String(offset));
        query.set("prefix_sha256", hash.copy().digest("hex"));
      }
      const upload = new ReadableStream<Uint8Array>({
        start(controller) {
          if (end > offset) controller.enqueue(bytes.subarray(offset, end));
          controller.close();
        },
      });
      const response = await this.#fetch(route + query, "PUT", undefined, undefined, undefined, {upload});
      const progress = await response.json().catch(() => { throw new ProtocolError("Invalid upload receipt"); }) as Wire.UploadProgress;
      check(progress.upload_id === uploadId && Number.isSafeInteger(progress.offset) && progress.offset >= 0 &&
        progress.offset <= bytes.byteLength && (probe || progress.offset === end), "Unexpected upload identity or cursor");
      hash.update(bytes.subarray(offset, progress.offset));
      check(progress.prefix_sha256 === hash.copy().digest("hex") && progress.complete === (progress.offset === bytes.byteLength),
        "Upload prefix or completion mismatch");
      if (progress.complete) {
        check(progress.prefix_sha256 === sha256, "Upload source changed");
        return sha256;
      }
      offset = progress.offset;
      probe = false;
    }
  }

  /** Cancel the pending upload without deleting a published file. */
  async cancelUpload(sandbox: Id, path: string, bytes: Uint8Array, uploadId: Id) {
    const {route, query} = this.#uploadRoute(sandbox, path, bytes, uploadId);
    await this.request(route + query, "DELETE");
  }

  /** Stream one replacement. After an ambiguous transport failure, check the destination before retrying. */
  async uploadFile(sandbox: Id, path: string, source: AsyncIterable<Uint8Array> | Iterable<Uint8Array> | Uint8Array) {
    const hash = createHash("sha256");
    const chunks = source instanceof Uint8Array ? [source] : source;
    let bytes = 0;
    async function* frames() {
      for await (const chunk of chunks) {
        check(chunk instanceof Uint8Array, "Invalid upload chunk");
        bytes += chunk.byteLength;
        check(bytes <= 16777216, "File exceeds upload limit");
        hash.update(chunk);
        yield chunk;
      }
    }
    const iterator = frames();
    const stream = new ReadableStream<Uint8Array>({
      async pull(controller) {
        const frame = await iterator.next();
        if (frame.done) controller.close();
        else controller.enqueue(frame.value);
      },
      async cancel() { await iterator.return(undefined); },
    });
    const route = "v1/sandboxes/" + id(sandbox) + "/files/content?" + new URLSearchParams({path});
    const response = await this.#fetch(route, "PUT", undefined, undefined, undefined, {upload: stream});
    const digest = hash.digest("hex");
    check(response.status === 204 && response.headers.get("x-content-sha256") === digest,
      "File upload digest mismatch");
    return digest;
  }

  /** Finish iteration to verify the digest. Discard any partially written output on failure. */
  async *downloadFile(sandbox: Id, path: string, max = 16777216,
                      previous?: {prefix: Uint8Array; sha256: string}) {
    check(Number.isSafeInteger(max) && max > 0 && max <= 16777216, "Invalid read limit");
    const hash = createHash("sha256");
    let bytes = 0;
    if (previous) {
      bytes = previous.prefix.byteLength;
      check(bytes > 0 && bytes < max && /^[a-f0-9]{64}$/.test(previous.sha256), "Invalid resume prefix or SHA-256");
      hash.update(previous.prefix);
    }
    const resume = previous && {offset: bytes, sha256: previous.sha256};
    const query = new URLSearchParams({path, max_bytes: String(max)});
    const route = "v1/sandboxes/" + id(sandbox) + "/files/content?" + query;
    const response = await this.#fetch(route, "GET", undefined, undefined, undefined, {resume});
    check(response.body, "Missing workspace file body");
    const reader = response.body.getReader();
    try {
      const length = response.headers.get("content-length") ?? "";
      const expected = response.headers.get("x-content-sha256") ?? "";
      const total = Number(length) + bytes;
      check(response.status === (resume ? 206 : 200) && response.headers.get("content-type") === "application/octet-stream" &&
        /^[0-9]{1,8}$/.test(length) && total <= max && /^[a-f0-9]{64}$/.test(expected),
        "Invalid workspace download headers");
      if (resume) {
        const range = "bytes " + bytes + "-" + (total - 1) + "/" + total;
        check(total > bytes && expected === resume.sha256 && response.headers.get("content-range") === range,
          "File resume mismatch");
      }
      for (;;) {
        const chunk = await reader.read().catch(() => { throw new TransportError(); });
        if (chunk.done) break;
        bytes += chunk.value.byteLength;
        check(bytes <= total, "Excess workspace file bytes");
        hash.update(chunk.value);
        yield chunk.value;
      }
      check(bytes === total && hash.digest("hex") === expected, "File length or digest mismatch");
    } finally {
      await reader.cancel().catch(() => {});
    }
  }

  async readFile(sandbox: Id, path: string, max = 16777216) {
    check(Number.isSafeInteger(max) && max > 0 && max <= 16777216, "Invalid read limit");
    const query = new URLSearchParams({path, max_bytes:String(max)});
    const data = await this.request<{data_base64:string}>("v1/sandboxes/" + id(sandbox) + "/files?" + query);
    const bytes = decode(data.data_base64);
    check(bytes.length <= max, "File exceeds read limit");
    return bytes;
  }
  async writeFile(sandbox: Id, path: string, data: string | Uint8Array) {
    const bytes = Buffer.from(data);
    check(bytes.length <= 16777216, "File exceeds upload limit");
    await this.request("v1/sandboxes/" + id(sandbox) + "/files", "PUT",
      {path, data_base64:bytes.toString("base64")});
  }
  // Only typed operations with server-side replay protection may retry a write.
  async #submit<T>(path: string, method: "POST" | "DELETE", request: unknown, key: string): Promise<T> {
    check(typeof key === "string" && /^[!-~]{1,128}$/.test(key), "Invalid idempotency key");
    const body = structuredClone(request);
    for (let attempt = 0; ; attempt++) {
      try {
        return await this.request<T>(path, method, body, key);
      } catch (error) {
        if (error instanceof TransportError && attempt < 2) {
          await sleep(100 * 2 ** attempt);
          continue;
        }
        if (error instanceof TransportError || (error instanceof ApiError && error.code === "backend_unavailable")) {
          throw new UncertainRequest(key);
        }
        throw error;
      }
    }
  }
  /** Submit a command once logically, replaying only the frozen payload with the same key. */
  async start(sandbox: Id, command: Command, key: string) {
    const result = await this.#submit<Execution>("v1/sandboxes/" + id(sandbox) + "/commands", "POST", command, key);
    check(id(result.id) && result.sandbox_id === sandbox, "Execution target mismatch");
    return result;
  }
  async execution(executionId: Id) {
    const result = await this.request<Execution>("v1/executions/" + id(executionId));
    check(result.id === executionId, "Execution identity mismatch");
    return result;
  }
  /** Request cancellation. Call observe to verify completion and cleanup. */
  async cancel(executionId: Id) {
    const result = await this.request<Execution>("v1/executions/" + id(executionId) + "/cancel", "POST");
    check(result.id === executionId, "Cancellation identity mismatch");
    return result;
  }
  async run(sandbox: Id, command: Command, key: string = randomUUID()) {
    const timeoutMs = ((command.timeout_seconds ?? 300) + 60) * 1000;
    const limit = command.max_output_bytes ?? 4194304;
    const execution = await this.start(sandbox, command, key);
    return this.observe(sandbox, execution.id, timeoutMs, limit);
  }
  /** Replay a command from its ID and reconnect at the last confirmed event. Timeout only ends the wait. */
  async observe(sandbox: Id, executionId: Id, timeoutMs = 60000, maxOutputBytes = 4194304) {
    id(sandbox);
    const path = "v1/executions/" + id(executionId);
    check(Number.isSafeInteger(maxOutputBytes) && maxOutputBytes > 0 && maxOutputBytes <= 67108864,
      "Invalid execution output limit");
    check(Number.isSafeInteger(timeoutMs) && timeoutMs >= 0 && timeoutMs <= 2147483647, "Invalid timeout");
    if (timeoutMs === 0) throw new WaitTimeout(executionId);
    const deadline = AbortSignal.timeout(timeoutMs);
    let after = 0;
    const stdout: Buffer[] = [], stderr: Buffer[] = [];
    let total = 0;
    try {
      for (let attempt = 0; attempt < 3; attempt++) {
        try {
          const response = await this.#fetch(path + "/events?after=" + after, "GET", undefined, undefined, deadline);
          for await (const event of executionEvents(response, executionId, after)) {
            if (event.kind === "stdout" || event.kind === "stderr") {
              check(event.data.encoding === "base64", "Invalid output encoding");
              const data = decode(event.data.data);
              total += data.length;
              check(total <= maxOutputBytes, "Output exceeds limit");
              (event.kind === "stdout" ? stdout : stderr).push(data);
            }
            if (event.kind === "completed") {
              // Confirm the durable terminal record before returning the streamed output.
              const result = await this.request<Execution>(path, "GET", undefined, undefined, deadline);
              check(result.id === executionId && result.sandbox_id === sandbox && result.cleanup === "complete"
                && result.id === event.data.id && result.sandbox_id === event.data.sandbox_id
                && result.state === event.data.state && result.exit_code === event.data.exit_code
                && result.cleanup === event.data.cleanup && result.output_truncated === event.data.output_truncated
                && ["succeeded","failed","cancelled","timed_out"].includes(result.state)
                && (result.state !== "succeeded" || result.exit_code === 0), "Invalid completion");
              return {execution:result, stdout:Buffer.concat(stdout), stderr:Buffer.concat(stderr)};
            }
            after = event.sequence;
          }
        } catch (error) {
          if (!(error instanceof TransportError) || attempt === 2) throw error;
          await sleep(100, undefined, {signal:deadline});
        }
      }
      throw new ProtocolError("Missing terminal event");
    } catch (error) {
      if (deadline.aborted) throw new WaitTimeout(executionId);
      throw new ObservationError(executionId, error);
    }
  }
  async workspace(workspace: Id) {
    const state = await this.request<Workspace>("v1/workspaces/"+id(workspace)+"/desktop-state");
    check(state.workspace_id === workspace && id(state.sandbox_id) &&
      Number.isSafeInteger(state.generation) && state.generation > 0 &&
      (state.generation === 1) === (workspace === state.sandbox_id), "Invalid workspace identity");
    return state;
  }
  async connect(workspace: Id, autoResume = false) {
    const desktop = new Desktop(this, await this.workspace(workspace));
    if (autoResume && desktop.state.phase === "hibernated") await desktop.resume();
    return desktop;
  }
  async createDesktop(key: string, options: DesktopOptions = {}) {
    const {image} = await this.request<{image:string}>("desktop/defaults.json");
    check(/^sha256:[a-f0-9]{64}$/.test(image), "Desktop image unavailable");
    const metadata: Record<string,string> = {};
    const argv = [helper,"serve"];
    if (options.size && options.size !== "1024x768") {
      check(["1280x720","1600x900"].includes(options.size), "Unsupported display size");
      metadata["desktop.size"] = options.size;
      argv.push("--size", options.size);
    }
    if (options.idleSeconds !== undefined) {
      check(Number.isInteger(options.idleSeconds) && options.idleSeconds >= Wire.DESKTOP_MIN_IDLE_SECONDS &&
        options.idleSeconds <= Wire.DESKTOP_MAX_IDLE_SECONDS, "Invalid idle interval");
      metadata["desktop.idle_seconds"] = String(options.idleSeconds);
      metadata["desktop.policy"] = "v1";
    }
    if (options.retentionSeconds !== undefined) {
      check(Number.isInteger(options.retentionSeconds) && options.retentionSeconds >= Wire.DESKTOP_MIN_RETENTION_SECONDS &&
        options.retentionSeconds < 4294967296, "Invalid retention");
      metadata["desktop.retention_seconds"] = String(options.retentionSeconds);
      metadata["desktop.policy"] = "v1";
    }
    let created: Created;
    let serviceSeconds: number = Wire.DESKTOP_SERVICE_SECONDS;
    if (options.poolId !== undefined) {
      check(Object.keys(metadata).length === 0, "A desktop pool requires default display options");
      const path = "v1/sandbox-pools/" + id(options.poolId);
      const pool = await this.request<Wire.SandboxPool>(path);
      const template = pool.spec.template;
      const matches = (sandbox: {profile:string; image:string; resources?:Resources}) =>
        sandbox.profile === "local-firecracker" && sandbox.image === image &&
        sandbox.resources?.cpu_millis === 1000 && sandbox.resources.memory_bytes === 536870912 &&
        sandbox.resources.pids === 256;
      check(pool.id === options.poolId && matches(template) &&
        template.required_capabilities?.includes("memory_snapshot"), "Pool is not for the installed desktop");
      const claim = await this.#submit<Wire.SandboxPoolClaim>(path + "/claims", "POST", undefined, key);
      created = claim.allocation;
      const taken = Date.parse(claim.claimed_at);
      const remaining = Math.floor(Date.parse(created.sandbox.expires_at) / 1000) - Math.floor(taken / 1000);
      check(claim.pool_id === options.poolId && matches(created.sandbox) &&
        created.operation.state === "succeeded" && Date.parse(created.sandbox.created_at) <= taken &&
        remaining >= 2 * Wire.DESKTOP_SNAPSHOT_RESERVE_SECONDS, "Invalid desktop claim");
      serviceSeconds = Math.min(serviceSeconds, remaining - Wire.DESKTOP_SNAPSHOT_RESERVE_SECONDS);
    } else {
      created = await this.#submit<Created>("v1/sandboxes","POST", {
        profile:"local-firecracker", image, ttl_seconds:Wire.DESKTOP_TTL_SECONDS, metadata,
        resources:{cpu_millis:1000,memory_bytes:536870912,pids:256},
        required_capabilities:["commands","files","memory_snapshot","network_isolation"]
      },key);
    }
    const sid = id(created.sandbox.id);
    check(created.operation.resource_id === sid, "Desktop target mismatch");
    await this.waitOperation(created.operation);
    try { return await this.connect(sid); }
    catch (err) { if (!(err instanceof ApiError && err.status === 404 && err.code === "not_found")) throw err; }
    const process = await this.start(sid,{argv,timeout_seconds:serviceSeconds,max_output_bytes:16384},"desktop-start-"+sid);
    await poll(async () => {
      const e = await this.request<Execution>("v1/executions/" + process.id);
      check(e.id === process.id && e.sandbox_id === sid && ["running","pending"].includes(e.state),
        "Display exited before enrollment");
      if (e.state === "pending") return;
      try {
        const binding = await this.request<Workspace>("v1/sandboxes/"+sid+"/desktop","POST");
        check(binding.workspace_id === sid && binding.sandbox_id === sid && binding.generation === 1,"Enrollment mismatch");
        return binding;
      } catch (err) {
        if (!(err instanceof ApiError && err.retryable && err.code === "backend_unavailable")) throw err;
      }
    }, 90000, sid);
    return this.connect(sid);
  }
  async viewer(state: Workspace) {
    const path = "v1/workspaces/"+id(state.workspace_id)+"/desktop/"+state.generation;
    const {ticket} = await this.request<{ticket:string}>(path+"/tickets","POST");
    check(/^[a-f0-9]{64}$/.test(ticket) && ticket !== this.#token, "Invalid desktop ticket");
    return new URL(path+"/viewer#ticket="+ticket,this.#base).href;
  }
}

const helper = "/usr/local/bin/goldenhoop-desktop";
export class Desktop {
  constructor(readonly client: Client, public state: Workspace) {}
  async #verify() {
    const state = await this.client.workspace(this.state.workspace_id);
    check(state.phase === "active" && state.sandbox_id === this.state.sandbox_id &&
      state.generation === this.state.generation, "Stale or inactive desktop");
  }
  async streamUrl() { await this.#verify(); return this.client.viewer(this.state); }
  async action(...args: string[]) {
    return this.actionWithKey(randomUUID(), ...args);
  }
  /** Reuse the original key and arguments to recover an ambiguous desktop interaction. */
  async actionWithKey(key: string, ...args: string[]) {
    await this.#verify();
    const timeout = args[0] === "browser" ? 30 : 15;
    const output = await this.client.run(this.state.sandbox_id, {argv:[helper,...args],timeout_seconds:timeout}, key);
    check(output.execution.state === "succeeded" && !output.execution.output_truncated, "Desktop operation failed");
    return output.stdout;
  }
  async screenshot() { return png(await this.action("screenshot")); }
  async click(x:number,y:number) { await this.action("click",String(x),String(y),"1"); }
  async type(text:string) { await this.action("write","--",text); }
  async press(chord:string) { await this.action("key",chord === "Enter" ? "Return" : chord); }
  async launch(app:"chromium"|"firefox"|"mousepad"|"xterm") { await this.action("launch",app); }
  async scroll(steps:number) { await this.action("scroll",String(steps)); }
  async drag(x:number,y:number,endX:number,endY:number) {
    await this.action("drag",String(x),String(y),String(endX),String(endY));
  }
  browser() { return new Browser(this); }
  async #transition(action:string, initial:string, pending:string, goal:string) {
    const {workspace_id:wid, generation, sandbox_id:sid} = this.state;
    const expected = action === "resume" ? generation+1 : generation;
    const current = await this.client.workspace(wid);
    if (current.phase === initial && current.generation === generation && current.sandbox_id === sid) {
      await this.client.request("v1/workspaces/"+wid+"/desktop/"+generation+"/"+action,"POST");
    }
    this.state = await poll(async () => {
      const s = await this.client.workspace(wid);
      if (s.phase === pending && s.generation === generation) return;
      check(s.phase === goal && s.generation === expected && (action === "resume") === (s.sandbox_id !== sid),
        "Unexpected desktop transition");
      return s;
    },420000,wid);
    return this.state;
  }
  hibernate() { return this.#transition("hibernate","active","hibernating","hibernated"); }
  resume() { return this.#transition("resume","hibernated","resuming","active"); }
  discard() { return this.#transition("discard","hibernated","discarding","discarded"); }
}

function png(bytes: Buffer) {
  check(bytes.subarray(0,8).toString("hex") === "89504e470d0a1a0a" &&
        bytes.subarray(-8).toString("hex") === "49454e44ae426082", "Incomplete PNG");
  return bytes;
}
export class Browser {
  constructor(private readonly desktop: Desktop) {}
  async #call<T>(action:string, params:Json = {}):Promise<T> {
    const output = await this.desktop.action("browser",JSON.stringify({action,...params}));
    const data = JSON.parse(output.toString());
    check(data && Object.hasOwn(data,"result"), "Missing browser result");
    return data.result;
  }
  goto(url:string) { return this.#call<string>("goto",{url}); }
  click(selector:string) { return this.#call<boolean>("click",{selector}); }
  fill(selector:string,value:string) { return this.#call<boolean>("fill",{selector,value}); }
  text(selector:string) { return this.#call<string>("text",{selector}); }
  snapshot() { return this.#call<Json>("snapshot"); }
  async screenshot() { return png(await this.desktop.action("browser",'{"action":"screenshot"}')); }
}
