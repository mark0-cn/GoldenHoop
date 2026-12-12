/** Node.js client. Use a separate, scoped token for each application. */
import { randomUUID } from "node:crypto";
import { setTimeout as sleep } from "node:timers/promises";

type Id = string;
type Json = Record<string, unknown>;
export type Resources = { cpu_millis: number; memory_bytes: number; pids: number };
export type CreateSandbox = {
  profile: string;
  image: string;
  resources?: Resources;
  ttl_seconds?: number;
  metadata?: Record<string, string>;
  required_capabilities?: string[];
  network?: Json;
};
export type Sandbox = CreateSandbox & {
  id: Id; state: string; desired_state: string; cleanup: string; expires_at: string;
};
export type Profile = { id: string; availability: string; capabilities: string[]; reason?: string };
export type Operation = { id: Id; resource_id: Id; state: string };
export type Execution = {
  id: Id; sandbox_id: Id; state: string; exit_code: number | null;
  cleanup: string; output_truncated: boolean;
};
export type Command = {
  argv: string[]; timeout_seconds?: number; cwd?: string;
  max_output_bytes?: number; env?: Record<string, string>;
};
export type Workspace = {
  workspace_id: Id; sandbox_id: Id; generation: number; phase: string;
};
type Created = { sandbox: Sandbox; operation: Operation };
type DesktopOptions = {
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
  if (!condition) throw new Error(message);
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
async function poll<T>(read: () => Promise<T | undefined>, timeout: number): Promise<T> {
  const end = performance.now() + timeout;
  do {
    const value = await read();
    if (value !== undefined) return value;
    await sleep(250);
  } while (performance.now() < end);
  throw new Error("Observation timed out. Reuse the original ID or idempotency key.");
}

export class ApiError extends Error {
  constructor(public readonly status: number, public readonly code: string, public readonly retryable: boolean) {
    super("GoldenHoop API " + status + " " + code);
  }
}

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

  async #fetch(path: string, method: string, body?: unknown, key?: string) {
    const url = new URL(path, this.#base);
    check(url.origin === this.#base.origin && url.pathname.startsWith(this.#base.pathname),
      "Invalid relative path");
    const headers = new Headers({ Authorization: "Bearer " + this.#token });
    if (body !== undefined) headers.set("Content-Type", "application/json");
    if (key !== undefined) {
      check(/^[!-~]{1,128}$/.test(key), "Invalid idempotency key");
      headers.set("Idempotency-Key", key);
    }
    const events = path.includes("/events?");
    if (events) headers.set("Accept", "text/event-stream");
    const response = await fetch(url, { method, headers, body: JSON.stringify(body),
      redirect: "error", signal: AbortSignal.timeout(events ? 60000 : 30000) });
    if (!response.ok) {
      const detail = await response.json().catch(() => ({})) as {code?: string; retryable?: boolean};
      throw new ApiError(response.status, detail.code ?? "unknown", detail.retryable === true);
    }
    return response;
  }

  /** Call a relative API route. The base path and origin cannot be changed. */
  async request<T>(path: string, method = "GET", body?: unknown, key?: string): Promise<T> {
    const response = await this.#fetch(path, method, body, key);
    return response.status === 204 ? undefined as T : await response.json() as T;
  }
  profiles() { return this.request<Profile[]>("v1/profiles"); }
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
    }, timeoutMs);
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
    const created = await this.request<Created>("v1/sandboxes", "POST", spec, key);
    return this.#running(created, spec);
  }
  async terminate(sandbox: Id, key: string) {
    const op = await this.request<Operation>("v1/sandboxes/" + id(sandbox), "DELETE", undefined, key);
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
    const result = await this.request<Created & {snapshot_id:Id}>(path+"/restore", "POST", {target}, key);
    check(result.snapshot_id === snapshot && result.sandbox.id !== source.source_sandbox_id,
      "Fork target mismatch");
    return this.#running(result, target);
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
  async start(sandbox: Id, command: Command, key: string) {
    const result = await this.request<Execution>("v1/sandboxes/" + id(sandbox) + "/commands", "POST", command, key);
    check(id(result.id) && result.sandbox_id === sandbox, "Execution target mismatch");
    return result;
  }
  /** Resume event observation from the last verified sequence, without resubmitting the command. */
  async run(sandbox: Id, command: Command, key: string = randomUUID()) {
    const execution = await this.start(sandbox, command, key);
    const path = "v1/executions/" + execution.id;
    let after = 0;
    const stdout: Buffer[] = [], stderr: Buffer[] = [];
    let total = 0;
    const end = performance.now() + ((command.timeout_seconds ?? 300) + 60) * 1000;
    do {
      let pending = "";
      const response = await this.#fetch(path + "/events?after=" + after, "GET");
      check(response.body && response.headers.get("content-type")?.startsWith("text/event-stream"), "Expected SSE");
      const reader = response.body.getReader();
      const utf8 = new TextDecoder("utf8", {fatal:true});
      try {
        for (;;) {
          let chunk;
          try { chunk = await reader.read(); } catch { break; }
          if (chunk.done) break;
          pending += utf8.decode(chunk.value, {stream:true});
          const frames = pending.split(/\r?\n\r?\n/);
          pending = frames.pop()!;
          check(pending.length <= 2 * 1024 * 1024, "Event too large");
          for (const frame of frames) {
            const line = frame.split(/\r?\n/).find(l => l.startsWith("data:"));
            if (!line) continue;
            const event = JSON.parse(line.slice(5));
            check(event.execution_id === execution.id && event.sequence === after+1, "Execution event mismatch");
            after++;
            if (event.kind === "stdout" || event.kind === "stderr") {
              check(event.data.encoding === "base64", "Invalid output encoding");
              const data = decode(event.data.data);
              total += data.length;
              check(total <= (command.max_output_bytes ?? 4194304), "Output exceeds limit");
              (event.kind === "stdout" ? stdout : stderr).push(data);
            }
            if (event.kind === "completed") {
              const result = await this.request<Execution>(path);
              check(result.id === execution.id && result.sandbox_id === sandbox && result.cleanup === "complete"
                && result.state === event.data.state && event.data.id === execution.id && event.data.sandbox_id === sandbox
                && ["succeeded","failed","cancelled","timed_out"].includes(result.state)
                && (result.state !== "succeeded" || result.exit_code === 0), "Invalid completion");
              return {execution:result, stdout:Buffer.concat(stdout), stderr:Buffer.concat(stderr)};
            }
          }
        }
      } finally { await reader.cancel().catch(() => {}); }
      await sleep(150);
    } while (performance.now() < end);
    throw new Error("Missing terminal event for execution " + execution.id);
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
      check(Number.isInteger(options.idleSeconds) && options.idleSeconds >= 30 && options.idleSeconds < 1200, "Invalid idle interval");
      metadata["desktop.idle_seconds"] = String(options.idleSeconds);
      metadata["desktop.policy"] = "v1";
    }
    if (options.retentionSeconds !== undefined) {
      check(Number.isInteger(options.retentionSeconds) && options.retentionSeconds >= 3600 && options.retentionSeconds < 4294967296, "Invalid retention");
      metadata["desktop.retention_seconds"] = String(options.retentionSeconds);
      metadata["desktop.policy"] = "v1";
    }
    const created = await this.request<Created>("v1/sandboxes","POST", {
      profile:"local-firecracker", image, ttl_seconds:1200, metadata,
      resources:{cpu_millis:1000,memory_bytes:536870912,pids:256},
      required_capabilities:["commands","files","memory_snapshot","network_isolation"]
    },key);
    const sid = id(created.sandbox.id);
    check(created.operation.resource_id === sid, "Desktop target mismatch");
    await this.waitOperation(created.operation);
    try { return await this.connect(sid); }
    catch (err) { if (!(err instanceof ApiError && err.status === 404 && err.code === "not_found")) throw err; }
    const process = await this.start(sid,{argv,timeout_seconds:1140,max_output_bytes:16384},"desktop-start-"+sid);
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
    }, 90000);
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
    await this.#verify();
    const timeout = args[0] === "browser" ? 30 : 15;
    const output = await this.client.run(this.state.sandbox_id, {argv:[helper,...args],timeout_seconds:timeout});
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
    },180000);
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
