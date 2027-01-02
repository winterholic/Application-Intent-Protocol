// Independent native workshop roster illustration, not fixed benchmark acceptance.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {readFileSync} from "node:fs";
import {cleanupTemp,startFixture} from "../../test-support/service-fixture.mjs";
import {pythonRun,tsClient,sdkEntry} from "../final-support.mjs";
const example=new URL("../../examples/public-s03-workshop-roster/",import.meta.url);
const phases=["initial","change1","change2"];
const seed="INSERT INTO ${S}.roster_person(id,label) VALUES (1,'Alder'),(2,'Birch'),(3,'Cedar'),(4,'Dune'),(5,'Elm'),(6,'Fern');";
after(cleanupTemp);
for(const [phaseIndex,phase] of phases.entries())for(const wire of ["decimal","safe"])test("public S03 workshop roster "+phase+" "+wire,{timeout:120000},async()=>{
 const definition=readFileSync(new URL(phase+"/app.aip",example),"utf8");
 const request=await import(new URL(phase+"/request.mjs",example).href);
 const f=await startFixture({definition,wire,seed,actors:{alder:1,birch:2,cedar:3,dune:4,elm:5,fern:6},sdkImport:sdkEntry});
 try{
  const id=n=>wire==="safe"?Number(n):String(n);
  const names=["alder","birch","cedar","dune","elm","fern"];
  const clients=Object.fromEntries(await Promise.all(names.map(async name=>[name,await tsClient(f,name)])));
  const create=async(who,resource,values,key)=>{
   const r=await clients[who].bundle(request.create(resource,values),{key});
   assert.equal(r.ok,true,JSON.stringify(r));assert.equal(r.created.length,1);assert.equal(r.created[0].resource,resource);
   assert.equal(typeof r.created[0].id,wire==="safe"?"number":"string");return r.created[0].id;
  };
  const raw=async(who,body,key)=>(await f.post("/apply",{request:body,key},{token:who})).body;
  const apply=async(who,body,key)=>{
   const r=await clients[who].apply(body,{key});assert.equal(r.ok,true,JSON.stringify(r));assert.deepEqual(r.changed,body.target.ids);return r;
  };
  const snap=()=>JSON.parse(f.sql("SELECT json_build_object('workshops',(SELECT coalesce(json_agg(json_build_array(id::text,code,label,organizer_id::text) ORDER BY id),'[]') FROM ${S}.workshop),'seats',(SELECT coalesce(json_agg(json_build_array(id::text,workshop_id::text,person_id::text,role) ORDER BY id),'[]') FROM ${S}.roster_seat),'departments',(SELECT coalesce(json_agg(json_build_array(id::text,workshop_id::text,code) ORDER BY id),'[]') FROM ${S}.work_department),'teams',(SELECT coalesce(json_agg(json_build_array(id::text,workshop_id::text,department_id::text,code) ORDER BY id),'[]') FROM ${S}.work_team),'links',(SELECT coalesce(json_agg(json_build_array(id::text,team_id::text,seat_id::text) ORDER BY id),'[]') FROM ${S}.work_team_seat))"));
  const reject=async(who,body,key,code,appCode)=>{
   const before=snap();const r=await raw(who,body,key);assert.equal(r.ok,false,JSON.stringify(r));
   if(code)assert.equal(r.code,code,JSON.stringify(r));if(appCode)assert.equal(r.appCode,appCode,JSON.stringify(r));
   assert.deepEqual(snap(),before,"refusal must not change roster or relationships");
  };
  const w1=await create("alder","Workshop",{code:"paper-studio",label:"Paper Studio"},"workshop-one");
  const w2=await create("birch","Workshop",{code:"loom-house",label:"Loom House"},"workshop-two");
  assert.deepEqual(snap().workshops.map(w=>[w[0],w[3]]),[[String(w1),"1"],[String(w2),"2"]],"organizer is server default actor");
  await reject("cedar",request.create("Workshop",{code:"forged",label:"Forged",organizer:id(1)}),"forged-organizer");
  const member=(who,shop,person,key,role)=>create(who,"RosterSeat",{workshop:shop,person:id(person),...(role?{role}:{})},key);
  const lead1=await member("alder",w1,1,"lead-one","ORGANIZER");
  const lead2=await member("birch",w2,2,"lead-two","ORGANIZER");
  const c1=await member("alder",w1,3,"cedar-one");
  const c2=await member("birch",w2,3,"cedar-two");
  const d1=await member("alder",w1,4,"dune-one");
  await reject("dune",request.create("RosterSeat",{workshop:w1,person:id(5),role:"ORGANIZER"}),"ordinary-cannot-create-seat");
  await reject("alder",request.create("RosterSeat",{workshop:w1,person:id(3)}),"duplicate-membership");
  // SDK caches are client-local; every independent observation after a
  // different client's write/raw request must use a fresh generated client.
  // Do not conflate durable server state with a different client's warm cache.
  const roster=async(who,shop)=>(await (await tsClient(f,who)).read(request.roster(shop))).rows;
  const shape=rows=>rows.map(x=>[String(x.id),String(x.workshop),String(x.person.id),x.person.label,x.role]);
  const firstExpected=[[String(lead1),String(w1),"1","Alder","ORGANIZER"],[String(c1),String(w1),"3","Cedar","MEMBER"],[String(d1),String(w1),"4","Dune","MEMBER"]];
  const otherExpected=[[String(lead2),String(w2),"2","Birch","ORGANIZER"],[String(c2),String(w2),"3","Cedar","MEMBER"]];
  assert.deepEqual(shape(await roster("cedar",w1)),firstExpected);assert.deepEqual(shape(await roster("cedar",w2)),otherExpected);
  assert.deepEqual(shape(await roster("dune",w1)),firstExpected);
  assert.deepEqual(await roster("dune",w2),[]);assert.deepEqual(await roster("elm",w1),[]);
  const dA=await create("alder","WorkDepartment",{workshop:w1,code:"cutting"},"dept-a");
  const dB=await create("alder","WorkDepartment",{workshop:w1,code:"binding"},"dept-b");
  const dOther=await create("birch","WorkDepartment",{workshop:w2,code:"weaving"},"dept-other");
  const team=await create("alder","WorkTeam",{workshop:w1,department:dA,code:"folding"},"team-a");
  const otherTeam=await create("birch","WorkTeam",{workshop:w2,department:dOther,code:"shuttle"},"team-other");
  const link1=await create("alder","WorkTeamSeat",{team,seat:c1},"link-cedar");
  const link2=await create("alder","WorkTeamSeat",{team,seat:d1},"link-dune");
  await reject("alder",request.create("WorkTeam",{workshop:w1,department:dOther,code:"cross"}),"cross-org-team");
  await reject("alder",request.create("WorkTeamSeat",{team,seat:c2}),"cross-org-seat");
  const teamView=async(who,department)=>(await (await tsClient(f,who)).read(request.departmentTeams(department))).rows;
  const links=async(who,which)=>(await (await tsClient(f,who)).read(request.teamMembers(which))).rows;
  const originalLinks=await links("cedar",team);
  assert.deepEqual(originalLinks.map(x=>[String(x.id),String(x.team),String(x.seat)]),[[String(link1),String(team),String(c1)],[String(link2),String(team),String(d1)]]);
  const originalTeam=(await teamView("cedar",dA))[0];
  assert.equal(originalTeam.id,team);assert.equal(originalTeam.department,dA);
  assert.deepEqual(await teamView("dune",dOther),[]);assert.deepEqual(await links("elm",team),[]);
  let plannerTeam;
  const promotion={apply:"RosterSeat.promote",target:{ids:[d1]}};
  if(phaseIndex===0){
   await reject("alder",promotion,"undeclared-promotion");
   await reject("dune",request.create("WorkTeam",{workshop:w1,department:dA,code:"planning"}),"not-planner");
   const duplicate=request.create("RosterSeat",{workshop:w1,person:id(6)});
   const replies=await Promise.all([raw("alder",duplicate,"parallel-membership-a"),raw("alder",duplicate,"parallel-membership-b")]);
   assert.equal(replies.filter(r=>r.ok===true).length,1,JSON.stringify(replies));
   assert.equal(f.sql("SELECT count(*) FROM ${S}.roster_seat WHERE workshop_id="+String(w1)+" AND person_id=6"),"1");
  }else{
   await reject("dune",request.promote(d1),"self-promotion","WIRE.FORBIDDEN");
   await reject("birch",request.promote(d1),"other-organizer");
   await apply("alder",request.promote(d1),"promote-dune");
   const settled=snap();
   await apply("alder",request.promote(d1),"promote-dune");assert.deepEqual(snap(),settled);
   await reject("alder",request.promote(d1),"repeat-promote","WIRE.RULE_REFUSED","ROLE_ALREADY_CHANGED");
   firstExpected[2][4]="PLANNER";
   assert.deepEqual(shape(await roster("dune",w1)),firstExpected);assert.deepEqual(shape(await roster("cedar",w2)),otherExpected);
   plannerTeam=await create("dune","WorkTeam",{workshop:w1,department:dA,code:"planning"},"planner-team");
   await reject("dune",request.create("WorkTeam",{workshop:w2,department:dOther,code:"cross-planning"}),"planner-only-own-org");
  }
  if(phaseIndex<2){
   await reject("alder",{apply:"WorkTeam.move",target:{ids:[team]},values:{department:dB}},"undeclared-move");
  }else{
   await reject("cedar",request.move(team,dB),"ordinary-cannot-move","WIRE.FORBIDDEN");
   // Dune cannot reference the other organization's unreadable department.
   await reject("dune",request.move(team,dOther),"unreadable-department","WIRE.MISSING_TARGET");
   // Cedar is already an ordinary dual member. Grant planning in only w1.
   // The target department is visible; the final same-workshop check must reject it.
   await apply("alder",request.promote(c1),"promote-dual-member");
   firstExpected[1][4]="PLANNER";
   assert.deepEqual(shape(await roster("cedar",w1)),firstExpected);
   assert.deepEqual(shape(await roster("cedar",w2)),otherExpected);
   await reject("cedar",request.move(team,dOther),"cross-org-visible-department","WIRE.CHECK_FAILED");
   await apply("dune",request.move(team,dB),"move-team");
   const settled=snap();await apply("dune",request.move(team,dB),"move-team");assert.deepEqual(snap(),settled);
   assert.deepEqual(await teamView("cedar",dB),[{...originalTeam,department:dB}]);
   assert.deepEqual((await teamView("cedar",dA)).map(t=>t.id),[plannerTeam]);
   assert.deepEqual(await links("cedar",team),originalLinks);
   assert.deepEqual(shape(await roster("cedar",w2)),otherExpected);
  }
  assert.equal((await teamView("birch",dOther))[0].id,otherTeam);
  assert.deepEqual(await roster("dune",w2),[]);
  const expected={roster:await roster("cedar",w1),teams:await teamView("cedar",phaseIndex===2?dB:dA),links:await links("cedar",team)};
  const py=pythonRun(f,`
print(json.dumps({"roster":binding.read_roster_seat(client,json.loads(os.environ["ROSTER"])),"teams":binding.read_work_team(client,json.loads(os.environ["TEAMS"])),"links":binding.read_work_team_seat(client,json.loads(os.environ["LINKS"]))}))
`,{token:"cedar",env:{ROSTER:JSON.stringify(request.roster(w1)),TEAMS:JSON.stringify(request.departmentTeams(phaseIndex===2?dB:dA)),LINKS:JSON.stringify(request.teamMembers(team))}});
  assert.deepEqual(py,expected);
  const final=snap();
  assert.deepEqual(final.links.map(x=>x.slice(1)),[[String(team),String(c1)],[String(team),String(d1)]]);
  assert.equal(final.teams.find(x=>x[0]===String(team))[2],String(phaseIndex===2?dB:dA));
  console.log(JSON.stringify({phase,wire,roster:expected.roster.length,team:String(team),department:String(phaseIndex===2?dB:dA),unchangedMemberLinks:final.links,illustrationOnly:true}));
 }finally{await f.stop();}
});
