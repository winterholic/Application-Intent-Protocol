// Independent public S07 native illustration; no public reference executable or holdout is imported.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {readFileSync} from "node:fs";
import {cleanupTemp,startFixture} from "../../test-support/service-fixture.mjs";
import {pythonRun,tsClient,sdkEntry} from "../final-support.mjs";
const phases=["initial","change1","change2"];
const example=new URL("../../examples/public-s07-grant-review/",import.meta.url);
const source=phase=>readFileSync(new URL(phase+"/app.aip",example),"utf8");
const seed="INSERT INTO ${S}.grant_participant(id,label,coordinates) VALUES (1,'Moss',false),(2,'Quartz',false),(3,'Juniper',false),(4,'Harbor',true);";
after(cleanupTemp);
for(const phase of phases)for(const wire of ["decimal","safe"])test("public S07 native illustration "+phase+" "+wire,{timeout:120000},async()=>{
 const f=await startFixture({definition:source(phase),seed,wire,actors:{moss:1,quartz:2,juniper:3,harbor:4},sdkImport:sdkEntry});
 try{
  const id=n=>wire==="safe"?Number(n):String(n);
  const canon=n=>{assert.equal(typeof n,wire==="safe"?"number":"string");assert.match(String(n),/^[1-9][0-9]*$/);return String(n);};
  let clients;
  const reconnect=async()=>{clients=Object.fromEntries(await Promise.all(["moss","quartz","juniper","harbor"].map(async name=>[name,await tsClient(f,name)])));};
  await reconnect();
  const values=code=>({code,title:"Repair workshop",firstReviewer:id(1),secondReviewer:id(2),firstDue:15,secondDue:20,
   firstComplete:false,secondComplete:false,firstResumed:false,secondResumed:false,completedReviews:0,confirmed:false});
  const create=async(code,key)=>{
   const r=await clients.harbor.bundle({atomic:[{create:"GrantApplication",values:values(code)}]},{key});
   assert.equal(r.ok,true,JSON.stringify(r));assert.equal(r.created.length,1);assert.equal(r.created[0].resource,"GrantApplication");
   canon(r.created[0].id);return r.created[0].id;
  };
  const app=await create("tool-room","application");
  const request=(action,row,extra={})=>({apply:"GrantApplication."+action,target:{ids:[row]},...extra});
  const apply=async(who,action,row,key,extra={})=>{
   const r=await clients[who].apply(request(action,row,extra),{key});
   assert.equal(r.ok,true,JSON.stringify(r));assert.deepEqual(r.changed.map(canon),[canon(row)]);return r;
  };
  const deny=async(who,action,row,key,extra={})=>{
   const r=await f.post("/apply",{request:request(action,row,extra),key},{token:who});
   assert.equal(r.body.ok,false,JSON.stringify(r.body));return r.body.code;
  };
  const snapshot=()=>JSON.parse(f.sql("SELECT json_build_object('applications',(SELECT json_agg(json_build_array(id::text,code,first_reviewer_id::text,second_reviewer_id::text,first_complete,second_complete,first_resumed,second_resumed,completed_reviews,confirmed) ORDER BY id) FROM ${S}.grant_application),'reviews',(SELECT coalesce(json_agg(json_build_array(id::text,application_id::text,step,reviewer_id::text,completion_order) ORDER BY application_id,completion_order),'[]') FROM ${S}.grant_review))"));
  const appQuery=row=>({read:"GrantApplication",select:["id","code","title","firstDue","secondDue","firstComplete","secondComplete","firstResumed","secondResumed","completedReviews","confirmed",{firstReviewer:{select:["id","label"]}},{secondReviewer:{select:["id","label"]}}],filter:[{field:"id",op:"eq",value:row}],sort:[{field:"id",dir:"asc"}]});
  const reviewQuery=row=>({read:"GrantReview",select:["id","application","step","completionOrder",{reviewer:{select:["id","label"]}}],filter:[{field:"application",op:"eq",value:row}],sort:[{field:"completionOrder",dir:"asc"}]});
  const observe=async(row)=>{
   const reader=await tsClient(f,"harbor");
   const apps=(await reader.read(appQuery(row))).rows;
   assert.equal(apps.length,1);
   return {application:apps[0],reviews:(await reader.read(reviewQuery(row))).rows};
  };
  const counts=(view,total,confirmed)=>{
   assert.equal(view.application.completedReviews,total);assert.equal(view.application.confirmed,confirmed);assert.equal(view.reviews.length,total);
  };
  const reviewShape=r=>[canon(r.id),r.step,canon(r.reviewer.id),r.reviewer.label,r.completionOrder];
  let before=snapshot();
  counts(await observe(app),0,false);
  // Both the coordinator and a wrong reviewer are not the assignee.
  await deny("harbor","completeSecond",app,"not-assigned");
  assert.deepEqual(snapshot(),before);
  // Complete slot two first: the receipt order is actual completion sequence, not step ordinal.
  await apply("quartz","completeSecond",app,"review-second");
  const half=await observe(app);counts(half,1,false);
  assert.equal(half.application.secondComplete,true);assert.equal(half.application.firstComplete,false);
  const secondReceipt=reviewShape(half.reviews[0]);
  assert.deepEqual(secondReceipt.slice(1),["second","2","Quartz",1]);
  before=snapshot();
  await apply("quartz","completeSecond",app,"review-second");
  assert.deepEqual(snapshot(),before,"same key replays the settled write instead of increasing quorum");
  await deny("quartz","completeSecond",app,"already-complete");
  await deny("quartz","completeFirst",app,"wrong-first-reviewer");
  assert.deepEqual(snapshot(),before);
  let assigned="moss",assignee="1",label="Moss";
  if(phase==="initial"){
   await deny("harbor","reassignFirst",app,"undeclared-reassign",{values:{firstReviewer:id(3)}});
   assert.deepEqual(snapshot(),before);
  }else{
   await deny("harbor","reassignSecond",app,"completed-immutable",{values:{secondReviewer:id(3)}});
   await deny("moss","reassignFirst",app,"not-coordinator",{values:{firstReviewer:id(3)}});
   assert.deepEqual(snapshot(),before);
   await apply("harbor","reassignFirst",app,"reassign-pending",{values:{firstReviewer:id(3)}});
   assigned="juniper";assignee="3";label="Juniper";
   const reassigned=await observe(app);counts(reassigned,1,false);
   assert.equal(canon(reassigned.application.firstReviewer.id),assignee);
   assert.deepEqual(reassigned.reviews.map(reviewShape),[secondReceipt]);
   assert.equal(canon(reassigned.application.secondReviewer.id),"2");
   before=snapshot();
   await deny("moss","completeFirst",app,"previous-assignee");
   assert.deepEqual(snapshot(),before);
  }
  if(phase!=="change2"){
   await deny("harbor","resumeFirst",app,"undeclared-resume",{input:{tick:15}});
   assert.deepEqual(snapshot(),before);
  }else{
   // Logical public-pilot clock is explicit harness input, not a background scheduler.
   await deny("harbor","resumeFirst",app,"before-due",{input:{tick:14}});
   assert.equal(await deny("moss","resumeFirst",app,"not-coordinator-resume",{input:{tick:15}}),"WIRE.FORBIDDEN");
   assert.deepEqual(snapshot(),before);
   await f.restart();
   await reconnect();
   assert.deepEqual(snapshot(),before,"actual server restart retained PG state");
   const restarted=await observe(app);counts(restarted,1,false);
   assert.deepEqual(restarted.reviews.map(reviewShape),[secondReceipt]);
   assert.equal(restarted.application.firstResumed,false);
   await apply("harbor","resumeFirst",app,"due-resume",{input:{tick:15}});
   const resumed=await observe(app);counts(resumed,1,false);
   assert.equal(resumed.application.firstResumed,true);assert.equal(resumed.application.secondResumed,false);
   assert.deepEqual(resumed.reviews.map(reviewShape),[secondReceipt]);
   before=snapshot();
   await f.restart();
   await reconnect();
   assert.deepEqual(snapshot(),before);
   await apply("harbor","resumeFirst",app,"due-resume",{input:{tick:15}});
   await deny("harbor","resumeFirst",app,"second-resume",{input:{tick:30}});
   await deny("harbor","resumeSecond",app,"complete-is-not-due",{input:{tick:30}});
   assert.deepEqual(snapshot(),before,"resume marker survives restart and no fresh attempt repeats");
  }
  await apply(assigned,"completeFirst",app,"review-first");
  const done=await observe(app);counts(done,2,true);
  assert.equal(done.application.firstComplete,true);assert.equal(done.application.secondComplete,true);
  assert.deepEqual(reviewShape(done.reviews[0]),secondReceipt);
  const firstReceipt=reviewShape(done.reviews[1]);
  assert.deepEqual(firstReceipt.slice(1),["first",assignee,label,2]);
  assert.notEqual(firstReceipt[0],secondReceipt[0]);
  const actual=snapshot();
  assert.deepEqual(actual.reviews,[[secondReceipt[0],canon(app),"second","2",1],[firstReceipt[0],canon(app),"first",assignee,2]]);
  assert.deepEqual(actual.applications[0],[canon(app),"tool-room",assignee,"2",true,true,phase==="change2",false,2,true]);
  await deny(assigned,"completeFirst",app,"completed-once");
  assert.deepEqual(snapshot(),actual);
  if(phase==="change2"){
   const py=pythonRun(f,`
apps=binding.read_grant_application(client,json.loads(os.environ["APP"]))
reviews=binding.read_grant_review(client,json.loads(os.environ["REVIEWS"]))
print(json.dumps({"application":apps[0],"reviews":reviews}))
`,{token:"harbor",env:{APP:JSON.stringify(appQuery(app)),REVIEWS:JSON.stringify(reviewQuery(app))}});
   assert.deepEqual(py,done);
  }
  if(phase==="initial"){
   // Independently exercise the ordinary competing approvals of another application.
   // Either commit order is valid, but exactly two distinct receipts and slots count.
   const concurrent=await create("safety-supplies","concurrent-app");
   await Promise.all([apply("moss","completeFirst",concurrent,"parallel-first"),apply("quartz","completeSecond",concurrent,"parallel-second")]);
   const result=await observe(concurrent);counts(result,2,true);
   assert.deepEqual(result.reviews.map(r=>r.completionOrder),[1,2]);
   assert.deepEqual(result.reviews.map(r=>r.step).sort(),["first","second"]);
   assert.deepEqual(result.reviews.map(r=>canon(r.reviewer.id)).sort(),["1","2"]);
   assert.equal(new Set(result.reviews.map(r=>canon(r.id))).size,2);
  }
  console.log(JSON.stringify({phase,wire,application:canon(app),reviewIds:[secondReceipt[0],firstReceipt[0]],completed:2,restarted:phase==="change2",illustrationOnly:true}));
 }finally{await f.stop();}
});
