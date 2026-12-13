import assert from "node:assert/strict";
import { test } from "node:test";
import { createServer } from "node:http";
import { createHash } from "node:crypto";
import { Client, environment, ObservationError, UncertainRequest, WaitTimeout, Protocol } from "../dist/index.js";

const box = "11111111-1111-4111-8111-111111111111";
const eid = "22222222-2222-4222-8222-222222222222";
const job = "33333333-3333-4333-8333-333333333333";

test("workspace streaming verifies raw bytes and rejects a corrupt digest", async t => {
  let file = Buffer.alloc(0);
  const server = createServer(async (req, res) => {
    assert.equal(req.headers.authorization, "Bearer test-key");
    const url = new URL(req.url, "http://localhost");
    assert.equal(url.pathname, "/prefix/v1/sandboxes/" + box + "/files/content");
    if (req.method === "PUT") {
      assert.equal(req.headers["content-type"], "application/octet-stream");
      const parts = [];
      for await (const chunk of req) parts.push(chunk);
      file = Buffer.concat(parts);
      res.statusCode = 204;
    }
    const digest = createHash("sha256").update(file).digest("hex");
    res.setHeader("x-content-sha256", url.searchParams.get("path") === "bad" ? "0".repeat(64) : digest);
    if (req.method === "GET") {
      res.setHeader("content-length", file.length);
      res.setHeader("content-type", "application/octet-stream");
      res.end(file);
    } else res.end();
  });
  await new Promise(resolve => server.listen(0, "127.0.0.1", resolve));
  t.after(() => server.close());
  const client = new Client("http://127.0.0.1:" + server.address().port + "/prefix/", "test-key");
  const parts = [Buffer.from([0, 255]), Buffer.alloc(1048576, 31)];
  await client.uploadFile(box, "a file", parts);
  assert.deepEqual(file, Buffer.concat(parts));
  async function read(path) {
    const received = [];
    for await (const chunk of client.downloadFile(box, path)) received.push(chunk);
    return Buffer.concat(received);
  }
  assert.deepEqual(await read("a file"), file);
  await assert.rejects(read("bad"), /digest mismatch/);
});

async function fixture(t, handle) {
  const server = createServer(async (req,res) => {
    assert.equal(req.headers.authorization, "Bearer test-key");
    assert.ok(req.url.startsWith("/prefix/"));
    let data = "";
    for await (const chunk of req) data += chunk;
    const body = data ? JSON.parse(data) : null;
    const result = handle(req.url.slice(8), body, req, res);
    if (!res.writableEnded && !res.destroyed) {
      res.setHeader("Content-Type","application/json");
      res.end(JSON.stringify(result));
    }
  });
  await new Promise(resolve => server.listen(0,"127.0.0.1",resolve));
  t.after(() => server.close());
  return new Client("http://127.0.0.1:"+server.address().port+"/prefix","test-key");
}

test("reject insecure endpoints, unrecognized templates and redirected credentials",async t => {
  assert.throws(() => new Client("http://remote.example","secret"),/HTTPS/);
  assert.throws(() => environment("../../other"));
  const client = await fixture(t,(_,__,___,res) => {
    res.writeHead(302, {location:"http://localhost:1/"});
    res.end();
  });
  await assert.rejects(client.profiles());
  await assert.rejects(client.request("../escape"),/relative/);
  await assert.rejects(client.request("https://example.com"),/relative/);
});

test("preserve a binary file and collect ordered SSE events across reconnect", async t => {
  const result = {id:eid,sandbox_id:box,state:"succeeded",exit_code:0,cleanup:"complete",output_truncated:false};
  let data;
  const client = await fixture(t,(path,body,req,res) => {
    const sid = "v1/sandboxes/"+box;
    if (path===sid+"/files") {data=body; return {};}
    if (path===sid+"/files?path=test.bin&max_bytes=3") return data;
    if (path===sid+"/commands") {
      assert.equal(req.headers["idempotency-key"],"cmd");
      return {...result,state:"pending"};
    }
    if (path==="v1/executions/"+eid) return result;
    const sequence = path.endsWith("after=0") ? 1 : 2;
    assert.equal(path,"v1/executions/"+eid+"/events?after="+(sequence-1));
    res.setHeader("Content-Type","text/event-stream");
    const event = {execution_id:eid,sequence,kind:sequence===1?"stdout":"completed",
      data:sequence===1?{encoding:"base64",data:"aGk="}:result};
    res.end("id: "+eid+":"+sequence+"\nevent: execution\ndata: "+JSON.stringify(event)+"\n\n");
  });
  const bytes = Buffer.from([255,0,42]);
  await client.writeFile(box,"test.bin",bytes);
  assert.deepEqual(await client.readFile(box,"test.bin",3),bytes);
  const response = await client.run(box,{argv:["echo","hi"]},"cmd");
  assert.equal(response.stdout.toString(),"hi");
  assert.equal(response.execution.exit_code,0);
});

test("fork requires rootfs and waits for a distinct running target",async t => {
  let kind="memory_and_disk";
  const target=environment("python");
  const sandbox={...target,id:eid,state:"running",desired_state:"running"};
  const operation={id:job,resource_id:eid,state:"succeeded"};
  const client = await fixture(t,(path,body,req) => {
    if(path==="v1/snapshots/"+box) return {id:box,kind,source_sandbox_id:box,state:"ready"};
    if(path.endsWith("/restore")) {
      assert.equal(req.headers["idempotency-key"],"branch-1");
      assert.deepEqual(body.target,target);
      return {snapshot_id:box,sandbox,operation};
    }
    if(path==="v1/operations/"+job) return operation;
    assert.equal(path,"v1/sandboxes/"+eid);
    return sandbox;
  });
  await assert.rejects(client.fork(box,target,"branch-1"),/rootfs/);
  kind="rootfs";
  assert.equal((await client.fork(box,target,"branch-1")).id,eid);
});

test("stale desktop handles cannot send browser input to a replacement",async t => {
  let generation=1;
  const client = await fixture(t,(path) => {
    assert.equal(path,"v1/workspaces/"+box+"/desktop-state");
    return {workspace_id:box,generation,sandbox_id:generation===1?box:eid,phase:"active"};
  });
  const desk = await client.connect(box);
  generation=2;
  await assert.rejects(desk.browser().click("#approve"),/Stale/);
});

test("ambiguous commands keep their key and accepted commands resume by execution ID", async t => {
  const accepted = {id:eid,sandbox_id:box,state:"pending",cleanup:"pending"};
  const result = {...accepted,state:"succeeded",cleanup:"complete",exit_code:0,output_truncated:false};
  const keys = [];
  const client = await fixture(t,(path,body,req,res) => {
    if (path.endsWith("/commands")) {
      keys.push(req.headers["idempotency-key"]);
      assert.deepEqual(body, {argv:["true"]});
      if (keys.length <= 3) {
        res.destroy();
        return;
      }
      return accepted;
    }
    assert.equal(req.method, "GET");
    if (path === "v1/executions/"+eid) return result;
    assert.equal(path, "v1/executions/"+eid+"/events?after=0");
    const event = {execution_id:eid,sequence:1,kind:"completed",data:result};
    res.setHeader("Content-Type", "text/event-stream");
    res.end("id: "+eid+":1\nevent: execution\ndata: "+JSON.stringify(event)+"\n\n");
  });
  const command = {argv:["true"]};
  await assert.rejects(client.run(box,command), error =>
    error instanceof UncertainRequest && error.idempotencyKey === keys[0]);
  assert.equal((await client.start(box,command,keys[0])).id,eid);
  await assert.rejects(client.observe(box,eid,0), error => error instanceof WaitTimeout && error.identity === eid);
  assert.deepEqual((await client.observe(box,eid)).execution,result);
  assert.deepEqual(keys,Array(4).fill(keys[0]));
});

test("a mismatched event cursor identifies the interrupted execution", async t => {
  const client = await fixture(t, (_,__,___,res) => {
    res.setHeader("Content-Type","text/event-stream");
    res.end("id: "+eid+":2\nevent: execution\ndata: "+JSON.stringify({execution_id:eid,sequence:1})+"\n\n");
  });
  await assert.rejects(client.observe(box,eid), error => error instanceof ObservationError && error.executionId === eid);
});

test("a warm desktop replays its original VM and refuses mismatched settings before claiming", async t => {
  const image = "sha256:" + "a".repeat(64);
  const template = {profile:"local-firecracker",image,required_capabilities:["memory_snapshot"],
    resources:{cpu_millis:1000,memory_bytes:536870912,pids:256}};
  const operation = {id:job,resource_id:box,state:"succeeded"};
  const sandbox = {...template,id:box,created_at:"2026-01-01T00:00:00Z",expires_at:"2026-01-01T00:20:00Z"};
  const claims = [];
  const client = await fixture(t,(path,body,req) => {
    if (path === "desktop/defaults.json") return {image};
    if (path === "v1/sandbox-pools/"+eid) return {id:eid,spec:{template}};
    if (path === "v1/sandbox-pools/"+eid+"/claims") {
      claims.push(req.headers["idempotency-key"]);
      assert.equal(body,null);
      return {pool_id:eid,claimed_at:"2026-01-01T00:04:00Z",allocation:{operation,sandbox}};
    }
    if (path === "v1/operations/"+job) return operation;
    assert.equal(path,"v1/workspaces/"+box+"/desktop-state");
    return {workspace_id:box,sandbox_id:box,generation:1,phase:"hibernated"};
  });
  const desktop = await client.createDesktop("one",{poolId:eid});
  assert.equal(desktop.state.workspace_id,box);
  await assert.rejects(client.createDesktop("two",{poolId:eid,size:"1280x720"}),/default display/);
  assert.deepEqual(claims,["one"]);
});

test("desktop policy leaves time for snapshot admission", async t => {
  const client = await fixture(t,path => {
    assert.equal(path, "desktop/defaults.json");
    return {image:"sha256:"+"a".repeat(64)};
  });
  assert.equal(Protocol.DESKTOP_MAX_IDLE_SECONDS + Protocol.DESKTOP_SNAPSHOT_RESERVE_SECONDS,
    Protocol.DESKTOP_SERVICE_SECONDS);
  for (const idleSeconds of [29,1081,1199]) {
    await assert.rejects(client.createDesktop("test",{idleSeconds}), /Invalid idle interval/);
  }
});
