import {test} from "node:test";
import assert from "node:assert/strict";
import {randomUUID} from "node:crypto";
import {createServer} from "node:http";
import {Client, ProtocolError, ApiError} from "../dist/index.js";

test("named environment uses the configured prefix and only server placement", async t => {
  const sid=randomUUID(), op=randomUUID(), seen=[];
  const box={id:sid,profile:"kubernetes-gvisor",image:"repo@sha256:"+"1".repeat(64),state:"running",desired_state:"running"};
  const operation={id:op,resource_id:sid,state:"succeeded"};
  const server=createServer(async(req,res)=>{
    seen.push(req.url);
    if(req.url==="/team/v1/environments/nodejs/sandboxes"){
      assert.equal(req.headers["idempotency-key"],"stable");
      let body="";for await(const chunk of req)body+=chunk;
      assert.deepEqual(JSON.parse(body),{ttl_seconds:180});
      res.end(JSON.stringify({operation,sandbox:box}));
    }else if(req.url==="/team/v1/operations/"+op) res.end(JSON.stringify(operation));
    else if(req.url==="/team/v1/sandboxes/"+sid) res.end(JSON.stringify(box));
    else {res.writeHead(403);res.end();}
  });
  await new Promise(resolve=>server.listen(0,"127.0.0.1",resolve));
  t.after(()=>server.close());
  const client=new Client("http://127.0.0.1:"+server.address().port+"/team","test");
  await assert.rejects(client.createEnvironment("../nodejs","bad"),ProtocolError);
  await assert.rejects(client.createEnvironment("nodejs","bad",{profile:"fake"}),ProtocolError);
  assert.equal(seen.length,0);
  assert.equal((await client.createEnvironment("nodejs","stable",{ttl_seconds:180})).id,sid);
  await assert.rejects(client.capabilities(),err=>err instanceof ApiError && err.code==="forbidden");
  assert.equal(seen.length,4);
});

test("withEnvironment cleans up its own accepted receipt even when polling fails",async t=>{
  const sid=randomUUID(), op=randomUUID(), stop=randomUUID();
  const calls=[];
  const server=createServer((req,res)=>{
    calls.push(req.method);
    if(req.method==="POST") return res.end(JSON.stringify({sandbox:{id:sid,image:"pinned",profile:"local-gvisor"},
      operation:{id:op,resource_id:sid}}));
    if(req.url==="/v1/operations/"+op){res.writeHead(503);return res.end();}
    if(req.method==="DELETE"||req.url==="/v1/operations/"+stop)
      return res.end(JSON.stringify({id:stop,resource_id:sid,state:"succeeded"}));
    res.end(JSON.stringify({id:sid,state:"terminated",cleanup:"complete"}));
  });
  await new Promise(resolve=>server.listen(0,"127.0.0.1",resolve));
  t.after(()=>server.close());
  const client=new Client("http://127.0.0.1:"+server.address().port,"test");
  await assert.rejects(client.withEnvironment("python",()=>assert.fail()),err=>err.sandboxId===sid&&err.operationId===op);
  assert.deepEqual(calls,["POST","GET","DELETE","GET","GET"]);
});

test("project and job receipts cannot silently switch sandboxes",async t=>{
  const sid=randomUUID(), job=randomUUID(), volume=randomUUID();
  const server=createServer((req,res)=>{
    if(req.url==="/v1/volumes/"+volume+"/open")return res.end(JSON.stringify({
      operation:{resource_id:sid},sandbox:{id:sid,metadata:{"goldenhoop.project":volume}}
    }));
    if(req.url==="/v1/sandboxes/"+sid+"/jobs")return res.end(JSON.stringify({id:job,sandbox_id:sid}));
    if(req.url==="/v1/sandboxes/"+sid+"/jobs/"+job)return res.end(JSON.stringify({id:job,sandbox_id:randomUUID()}));
    res.writeHead(404);res.end();
  });
  await new Promise(resolve=>server.listen(0,"127.0.0.1",resolve));
  t.after(()=>server.close());
  const client=new Client("http://127.0.0.1:"+server.address().port,"test");
  assert.equal((await client.openProject(volume,"open")).sandbox.id,sid);
  assert.equal((await client.submitJob(sid,{title:"test"},"run")).id,job);
  await assert.rejects(client.controlJob(sid,job,{action:"cancel",expected_revision:1},"stop"),ProtocolError);
});
