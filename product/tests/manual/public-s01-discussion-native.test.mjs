// Independent public S01 business demonstration; never executes the comparator.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {readFileSync} from "node:fs";
import {cleanupTemp,startFixture} from "../../test-support/service-fixture.mjs";
import {pythonRun,tsClient,sdkEntry} from "../final-support.mjs";
const phases=["initial","change1","change2"];
const example=new URL("../../examples/public-s01-discussion/",import.meta.url);
const source=phase=>readFileSync(new URL(phase+"/app.aip",example),"utf8");
const seed="INSERT INTO ${S}.participant(id,label,moderates) VALUES (1,'Cedar',false),(2,'Fern',false),(3,'Alder',true);";
after(cleanupTemp);
for(const phase of phases)for(const wire of ["decimal","safe"])test("public S01 native illustration "+phase+" "+wire,{timeout:120000},async()=>{
 const f=await startFixture({definition:source(phase),seed,wire,actors:{cedar:1,fern:2,alder:3},sdkImport:sdkEntry});
 try{
  const id=n=>wire==="safe"?Number(n):String(n);
  const canon=n=>{assert.equal(typeof n,wire==="safe"?"number":"string");return String(n);};
  let cedar=await tsClient(f,"cedar"),fern=await tsClient(f,"fern"),alder=await tsClient(f,"alder");
  const create=async(client,resource,values,key)=>{
   const r=await client.bundle({atomic:[{create:resource,values}]},{key});
   assert.equal(r.ok,true,JSON.stringify(r));assert.equal(r.created.length,1);assert.equal(r.created[0].resource,resource);
   canon(r.created[0].id);return r.created[0].id;
  };
  const topicValues={code:"tool-circle",author:id(1),title:"Borrowing the hand plane",state:"open"};
  const thread=await create(cedar,"DiscussionThread",topicValues,"topic-first");
  const other=await create(cedar,"DiscussionThread",{code:"other-thread",author:id(1),title:"Sharpening stones",state:"open"},"topic-other");
  const write=(who,key,request)=>f.post("/apply",{request,key},{token:who});
  const mutate=async(client,operation,row,key,values)=>{
   const request={apply:operation,target:{ids:[row]},...(values?{values}:{})};
   const response=await client.apply(request,{key});
   assert.equal(response.ok,true,JSON.stringify(response));return response;
  };
  const refusal=async(who,key,request)=>{
   const r=await write(who,key,request);assert.equal(r.body.ok,false,JSON.stringify(r.body));return r.body.code;
  };
  const snapshot=()=>JSON.parse(f.sql("SELECT json_build_object('threads',(SELECT json_agg(json_build_array(id::text,code,author_id::text,title,state,resolution) ORDER BY id) FROM ${S}.discussion_thread),'replies',(SELECT coalesce(json_agg(json_build_array(id::text,code,thread_id::text,author_id::text,body) ORDER BY id),'[]') FROM ${S}.discussion_reply))"));
  const threadQuery={read:"DiscussionThread",select:["id","code","state","resolution","title",{author:{select:["id","label"]}}],sort:[{field:"id",dir:"asc"}]};
  const replyQuery={read:"DiscussionReply",select:["id","code","thread","body",{author:{select:["id","label"]}}],filter:[{field:"thread",op:"eq",value:thread}],sort:[{field:"id",dir:"asc"}]};
  const read=async()=>{
   // Each reader is authoritative at observation time; existing SDK cache is
   // never used as cross-client invalidation evidence.
   cedar=await tsClient(f,"cedar");
   return {threads:(await cedar.read(threadQuery)).rows,replies:(await cedar.read(replyQuery)).rows};
  };
  let before=snapshot();
  if(phase!=="initial"){
   assert.equal(await refusal("alder","early-archive",{apply:"DiscussionThread.archive",target:{ids:[thread]}}),"WIRE.INVALID_STATE");
   assert.deepEqual(snapshot(),before);
  }
  const firstValues={code:"z-first",thread,author:id(2),body:"I can bring a plane."};
  const first=await create(fern,"DiscussionReply",firstValues,"reply-first");
  const second=await create(cedar,"DiscussionReply",{code:"a-second",thread,author:id(1),body:"Meet by the tool shed."},"reply-second");
  const replay=await create(fern,"DiscussionReply",firstValues,"reply-first");
  assert.equal(replay,first);
  const prior=await read();
  assert.deepEqual(prior.replies.map(r=>[canon(r.id),r.code,r.author.label]),[[canon(first),"z-first","Fern"],[canon(second),"a-second","Cedar"]]);
  assert.deepEqual(prior.replies.map(r=>canon(r.thread)),[canon(thread),canon(thread)]);
  before=snapshot();
  // The exact moderator-only transition is denied to an ordinary member.
  await refusal("fern","wrong-moderator",{apply:"DiscussionThread.acceptReport",target:{ids:[thread]}});
  assert.deepEqual(snapshot(),before);
  await mutate(alder,"DiscussionThread.acceptReport",thread,"accepted");
  const resolved=await read();
  assert.deepEqual(resolved.threads.map(r=>[canon(r.id),r.state,r.resolution]),[[canon(thread),"resolved","accepted"],[canon(other),"open",null]]);
  assert.deepEqual(resolved.replies,prior.replies);
  before=snapshot();
  await refusal("fern","late-reply",{create:"DiscussionReply",values:{code:"late",thread,author:id(2),body:"Late"}});
  assert.deepEqual(snapshot(),before);
  // AIP idempotency settles the original write receipt, not a reconstructed
  // current-view replay. Preserve this distinction from the public pilot.
  assert.equal(await create(fern,"DiscussionReply",firstValues,"reply-first"),first);
  assert.deepEqual(snapshot(),before);
  if(phase==="initial"){
   await refusal("alder","undeclared-archive",{apply:"DiscussionThread.archive",target:{ids:[thread]}});
   assert.deepEqual(snapshot(),before);
  }else{
   await mutate(alder,"DiscussionThread.archive",thread,"archive");
   const archived=await read();
   assert.equal(archived.threads[0].state,"archived");assert.equal(archived.threads[0].resolution,"accepted");
   assert.deepEqual(archived.replies,prior.replies);
   const archiveQuery={...threadQuery,filter:[{field:"state",op:"eq",value:"archived"}]};
   assert.deepEqual((await cedar.read(archiveQuery)).rows.map(r=>canon(r.id)),[canon(thread)]);
   const history=snapshot();
   if(phase==="change1"){
    await refusal("fern","undeclared-rename",{apply:"Participant.rename",target:{ids:[id(2)]},values:{label:"Fern Updated"}});
    assert.deepEqual(snapshot(),history);
   }else{
    await mutate(fern,"Participant.rename",id(2),"rename",{label:"Fern Updated"});
    const renamed=await read();
    assert.deepEqual(renamed.replies.map(r=>[canon(r.id),r.code,r.author.label]),[[canon(first),"z-first","Fern Updated"],[canon(second),"a-second","Cedar"]]);
    assert.deepEqual(renamed.replies.map(r=>[canon(r.author.id),r.body]),[[canon(id(2)),firstValues.body],[canon(id(1)),"Meet by the tool shed."]]);
    assert.deepEqual(renamed.threads,archived.threads);
    assert.deepEqual(snapshot(),history,"no reply/thread history rewrite");
    assert.equal(f.sql("SELECT label FROM ${S}.participant WHERE id=2"),"Fern Updated");
    assert.equal(await create(fern,"DiscussionReply",firstValues,"reply-first"),first);
    const py=pythonRun(f,`
threads=binding.read_discussion_thread(client,json.loads(os.environ["THREADS"]))
replies=binding.read_discussion_reply(client,json.loads(os.environ["REPLIES"]))
print(json.dumps({"threads":threads,"replies":replies}))
`,{token:"cedar",env:{THREADS:JSON.stringify(threadQuery),REPLIES:JSON.stringify(replyQuery)}});
    assert.deepEqual(py,renamed);
   }
  }
  const actual=snapshot();
  assert.deepEqual(actual.replies,[[canon(first),"z-first",canon(thread),"2",firstValues.body],[canon(second),"a-second",canon(thread),"1","Meet by the tool shed."]]);
  assert.equal(actual.threads[0][4],phase==="initial"?"resolved":"archived");
  assert.equal(actual.threads[1][4],"open");
  console.log(JSON.stringify({phase,wire,thread:canon(thread),replyIds:[canon(first),canon(second)],state:actual.threads[0][4],illustrationOnly:true}));
 }finally{await f.stop();}
});
