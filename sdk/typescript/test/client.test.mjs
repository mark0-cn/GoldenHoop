import assert from "node:assert/strict";
import { test } from "node:test";
import { createServer } from "node:http";
import { Client, environment, ObservationError, UncertainRequest, WaitTimeout, Protocol } from "../dist/index.js";

const box = "11111111-1111-4111-8111-111111111111";
const eid = "22222222-2222-4222-8222-222222222222";
const job = "33333333-3333-4333-8333-333333333333";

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
