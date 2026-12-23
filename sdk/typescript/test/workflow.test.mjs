import {test} from "node:test";
import assert from "node:assert/strict";
import {randomUUID, createHash} from "node:crypto";
import {Client,ProtocolError} from "../dist/index.js";

test("project scope, assignment and revision are independently checked",async t=>{
  const backup=globalThis.fetch;
  t.after(()=>{globalThis.fetch=backup});
  const client=new Client("https://example.invalid/team/","test-"+randomUUID());
  const space=randomUUID(), run=randomUUID(), who=randomUUID(), plan=randomUUID();
  globalThis.fetch=async (url,req)=>{
    if(url.pathname.endsWith("/catalog")){
      assert.equal(url.searchParams.get("space"),space);
      return Response.json({space,environments:[]});
    }
    if(url.pathname.endsWith("/team")){
      assert.equal(url.pathname,"/team/v1/workflow/"+space+"/team");
      if(req.method==="GET")return Response.json({id:space,revision:5});
      assert.equal(req.headers.get("idempotency-key"),"edit");
      return Response.json({space,revision:6});
    }
    const body=JSON.parse(req.body);
    assert.deepEqual(body,{action:"test_submit",assignee:who,plan_id:plan});
    return Response.json({run,awaiting:true,assignee:who});
  };
  assert.equal((await client.projectTeam(space)).revision,5);
  assert.equal((await client.projectCatalog(space)).space,space);
  assert.equal((await client.teamChange(space,5,{action:"rename",name:"QA"},"edit")).revision,6);
  await assert.rejects(client.teamChange(space,1,{action:"rename",name:"QA"},"edit"),ProtocolError);
  assert.equal((await client.testSubmit(space,plan,who,"submit")).run,run);
});

test("project uploads only missing chunks and verifies both identities",async t=>{
  const backup=globalThis.fetch;
  t.after(()=>{globalThis.fetch=backup});
  const client=new Client("https://example.invalid/team/","test-"+randomUUID());
  const space=randomUUID(), upload=randomUUID(), run=randomUUID();
  const data=Buffer.alloc(4*1024*1024+2,42);
  const sha256=createHash("sha256").update(data).digest("hex");
  let written=0;
  globalThis.fetch=async (url,req)=>{
    assert.equal(url.origin,"https://example.invalid");
    assert.ok(url.pathname.startsWith("/team/v1/workflow/"+space));
    if(req.method==="PUT"){
      assert.ok(url.pathname.endsWith(upload+"/1"));
      assert.equal((await new Response(req.body).arrayBuffer()).byteLength,2);
      written+=1;return new Response(null,{status:204});
    }
    if(req.method==="GET")return new Response(data);
    const body=JSON.parse(req.body);
    if(body.action==="upload_start"){
      assert.equal(body.spec.chunks.length,2);
      return Response.json({upload,missing:[1]});
    }
    if(body.action==="upload_finish"){
      assert.equal(req.headers.get("idempotency-key"),"stable-commit");
      return Response.json({space,id:upload,path:"test.bin",size:data.length,sha256});
    }
    assert.equal(body.action,"test_results");
    return Response.json({run,terminal:true,steps:[]});
  };
  const f=await client.storageUpload(space,"test.bin",data,"stable");
  assert.equal(written,1);
  assert.deepEqual(Buffer.from(await client.storageDownload(f)),data);
  await assert.rejects(client.storageDownload({...f,sha256:"0".repeat(64)}),ProtocolError);
  await assert.rejects(client.testResults(space,randomUUID()),ProtocolError);
  assert.equal((await client.testResults(space,run)).terminal,true);
});
