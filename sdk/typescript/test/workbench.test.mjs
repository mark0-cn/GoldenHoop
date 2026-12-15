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
