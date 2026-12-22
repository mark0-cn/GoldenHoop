import { test } from "node:test";
import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { createServer } from "node:http";
import { Client, ProtocolError } from "../dist/index.js";

test("launch, inspect and mutate a single generation under the configured prefix", async t => {
  const row={id:randomUUID(),sandbox_id:randomUUID(),desktop_workspace_id:null,generation:2,
    environment:"python",name:"remote",desktop:false,persistence:"files",state:"running",startup_execution:null};
  const route="/tenant/v1/sandboxes/"+row.id;
  let stale=false;
  const server=createServer(async(req,res)=>{
    let body=""; for await (const chunk of req)body+=chunk;
    const payload=body?JSON.parse(body):null;
    const send=value=>{res.setHeader("content-type","application/json");res.end(JSON.stringify(value));};
    if(req.url==="/tenant/v1/sandboxes/launch"){
      assert.equal(req.headers["idempotency-key"],"one");
      assert.deepEqual(payload,{environment:"python",persistence:"files"});
      return send(row);
    }
    if(req.url==="/tenant/v1/sandbox-inventory")return send({items:[{binding:row}]});
    if(req.url===route+"/binding")return send(stale?{...row,id:randomUUID()}:row);
    assert.equal(payload.generation,2);
    assert.equal(payload.sandbox_id,row.sandbox_id);
    if(req.url===route+"/variables")return send({...payload,id:row.id,settings_revision:3});
    assert.equal(req.url,route+"/lifecycle");
    assert.equal(payload.action,"close");
    return send({...row,state:"stopped",sandbox_id:null});
  });
  await new Promise(resolve=>server.listen(0,"127.0.0.1",resolve));
  t.after(()=>server.close());
  const c=new Client("http://127.0.0.1:"+server.address().port+"/tenant/","workbench-test");
  const launch=await c.launchSandbox({environment:"python",persistence:"files"},"one");
  assert.deepEqual(launch,row);
  assert.deepEqual((await c.sandboxInventory()).items[0].binding,row);
  assert.deepEqual(await c.sandboxBinding(row.id),row);
  assert.deepEqual((await c.setSandboxVariables(row,{MODE:"test"},2)).variables,{MODE:"test"});
  assert.equal((await c.sandboxAction(row,"close")).sandbox_id,null);
  await assert.rejects(c.sandboxAction(row,"delete"),ProtocolError);
  stale=true;
  await assert.rejects(c.sandboxBinding(row.id),ProtocolError);
});

test("paired project receipts fail closed for missing or replaced runs and stale saves", async t=>{
  const binding={id:randomUUID(),sandbox_id:randomUUID(),desktop_workspace_id:null,generation:9,
    environment:"python",name:"math",desktop:false,persistence:"files",state:"running",startup_execution:null};
  const grant={agent_id:randomUUID(),key_id:randomUUID(),binding,policy:{role:"developer",save:true,auto_save:false,wake:true,network:false,delete:false},
    expires_at:"2099-01-01T00:00:00Z",project_root:"/workspace/project",version:6};
  const server=createServer(async(req,res)=>{
    let body="";for await(const chunk of req)body+=chunk;
    const op=JSON.parse(body);
    assert.equal(op.logical_id,binding.id);
    const save=req.url.endsWith("/agent/save");
    if(save){assert.equal(op.expected_version,6);assert.equal(op.generation,9);}
    const swapped=req.headers["idempotency-key"]==="crossed";
    res.setHeader("content-type","application/json");
    res.end(JSON.stringify({...grant,binding:swapped?{...binding,id:randomUUID()}:binding,version:save?7:6}));
  });
  await new Promise(resolve=>server.listen(0,"127.0.0.1",resolve));
  t.after(()=>server.close());
  const client=new Client("http://127.0.0.1:"+server.address().port+"/tenant/","paired-test");
  const receipt=await client.agentConnect(binding.id,{expected:binding});
  assert.equal((await client.agentSave(receipt,"one")).version,7);
  await assert.rejects(client.agentSave(receipt,"crossed"),ProtocolError);
  for(const expires_at of [undefined,"2000-01-01T00:00:00Z","2099-01-01"]){
    await assert.rejects(client.agentSave({...receipt,expires_at},"expired"),ProtocolError);
  }
  await assert.rejects(client.agentConnect(binding.id,{expected:{...binding,generation:8}}),ProtocolError);
  await assert.rejects(client.agentConnect(binding.id,{expected:binding,wake:true}),ProtocolError);
});

test("QEMU launch is pinned to the requested version and disk mode", async t=>{
  const id=randomUUID();
  const row={id:randomUUID(),sandbox_id:randomUUID(),desktop_workspace_id:null,generation:1,
    environment:"qemu-"+id.replaceAll("-",""),name:"test",desktop:true,persistence:"machine",state:"running",startup_execution:null};
  const server=createServer(async(req,res)=>{
    let raw="";for await(const piece of req)raw+=piece;
    assert.equal(req.url,"/v1/sandboxes/launch");
    const {persistence}=JSON.parse(raw);
    assert.ok(["machine","memory","files"].includes(persistence));
    assert.deepEqual(JSON.parse(raw),{environment:row.environment,persistence,desktop:true});
    res.setHeader("content-type","application/json");
    res.end(JSON.stringify({...row,persistence}));
  });
  await new Promise(resolve=>server.listen(0,"127.0.0.1",resolve));
  t.after(()=>server.close());
  const c=new Client("http://127.0.0.1:"+server.address().port+"/","workbench-test");
  assert.deepEqual(await c.launchQemu(id,{desktop:true,persistence:"machine"},"same"),row);
  for(const persistence of ["memory","files"]){
    assert.deepEqual(await c.launchQemu(id,{desktop:true,persistence},persistence),{...row,persistence});
  }
  await assert.rejects(c.launchQemu(id,{persistence:"memory"},"same"),ProtocolError);
});

test("resource policies use the installation and exact revision", async t=>{
  const installation=randomUUID();
  const policy={global:{cpu_millis:4250},users:{},templates:{python:{sandboxes:0}}};
  const server=createServer(async(req,res)=>{
    assert.equal(req.url,"/tenant/v1/resource-policy");
    if(req.method==="PUT"){
      let text="";for await (const part of req)text+=part;
      const change=JSON.parse(text);
      assert.deepEqual(change.policy,policy);
      assert.equal(change.expected_revision,2);
    }
    res.setHeader("content-type","application/json");
    res.end(JSON.stringify({installation_id:installation,revision:req.method==="GET"?2:3,policy}));
  });
  await new Promise(resolve=>server.listen(0,"127.0.0.1",resolve));
  t.after(()=>server.close());
  const c=new Client("http://127.0.0.1:"+server.address().port+"/tenant/","test-resource-policy");
  assert.equal((await c.resourcePolicy()).revision,2);
  assert.equal((await c.updateResourcePolicy(installation,2,policy)).revision,3);
  await assert.rejects(c.updateResourcePolicy(randomUUID(),2,policy),ProtocolError);
});
