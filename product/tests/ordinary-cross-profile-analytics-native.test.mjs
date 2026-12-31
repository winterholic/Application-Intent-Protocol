// One ordinary analytic dashboard on managed/adopted PostgreSQL: parent
// releases, UTC report, exact windows and ordinary mutation.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {createHash,randomUUID} from "node:crypto";
import {readFileSync,writeFileSync} from "node:fs";
import {join} from "node:path";
import {spawn} from "node:child_process";
import {once} from "node:events";
import {cleanupTemp,startFixture,psql,run,binary,root} from "../test-support/service-fixture.mjs";
import {requireTestDatabase} from "../test-support/postgres-guard.mjs";
import {pythonRun,tsClient,sdkEntry} from "./final-support.mjs";
const definition=`
resource Analyst { fields { id: Id } }
actor Analyst
access everyone(a: Analyst) = true
resource Station {
 fields { id: Id; label: Text }
 rows read when true
 aggregate total: Decimal(14,2) { source Reading; sourceAccess everyone(actor); groupKey station; callerFilter none; rowOutput none; release sum(amount) }
 aggregate mean: Decimal(8,2)? { source Reading; sourceAccess everyone(actor); groupKey station; callerFilter none; rowOutput none; release avg(amount) }
 expose read { select id,label,total,mean; traverse readings via Reading.station { select id,amount; limit 2 }; sort id; budget { rows 10; depth 2; deadline 2s; cost 2000 } }
}
resource Reading {
 fields { id: Id; station: Station; category: Text; observed: Time; amount: Decimal(8,2)? }
 rows read when true
 transition revise { from true; allow true; patch amount }
 transition revisePresent { from amount != null; allow true; patch amount }
 expose apply revise { target id; bulk maxRows 1 }
 expose apply revisePresent { target id; bulk maxRows 1 }
 expose read {
  select id,station,category,observed,amount
  refIds station
  sort id,observed
  report category.value, observed.day; reportSum amount
  window running = sum amount partition station order observed rows unbounded preceding
  window moving = avg amount partition station order observed rows 1 preceding
  budget { rows 20; depth 1; deadline 2s; cost 2000; windowRows 100 }
 }
}
`;
const seed="INSERT INTO ${S}.analyst(id) VALUES(1); INSERT INTO ${S}.station(id,label) VALUES(1,'north'),(2,'south'),(3,'empty'); INSERT INTO ${S}.reading(id,station_id,category,observed,amount) VALUES "+
"(1,1,'north','2026-12-31T23:30:00-02:00',1.00),(2,1,'north','2027-01-01T01:30:00Z',1.01),(3,1,'north','2027-01-01T01:31:00Z',NULL),(4,1,'north','2026-12-31T23:59:00Z',NULL),"+
"(5,2,'south','2026-12-31T23:00:00Z',-2.00),(6,2,'south','2027-01-01T00:00:00Z',-3.25),(7,2,'south','2027-01-01T00:00:00Z',0.25),(8,2,'south','2027-01-01T00:01:00Z',NULL);";
const db=requireTestDatabase().raw;
const infraName=s=>"aip_infra_"+createHash("sha256").update(s).digest("hex").slice(0,52);
after(cleanupTemp);
async function launch(app,config,fingerprint){
 const child=spawn(binary,["service","serve",app,"--config",config],{cwd:root,env:{...process.env,AIP_TEST_DATABASE:db},stdio:["ignore","pipe","pipe"]});
 let out="",err="";
 child.stdout.setEncoding("utf8");child.stderr.setEncoding("utf8");
 child.stderr.on("data",c=>err+=c);
 const stop=async()=>{if(child.exitCode===null&&child.signalCode===null){const ended=once(child,"exit");child.kill("SIGTERM");await ended;}};
 try{
  const event=await new Promise((resolve,reject)=>{
   const t=setTimeout(()=>reject(Error("service start timeout "+err)),20000);
   child.stdout.on("data",c=>{out+=c;const n=out.indexOf("\n");if(n>=0){clearTimeout(t);try{resolve(JSON.parse(out.slice(0,n)));}catch(e){reject(e);}}});
   child.once("error",e=>{clearTimeout(t);reject(e);});
   child.once("exit",code=>{clearTimeout(t);reject(Error("service exit "+code+" "+err));});
  });
  assert.equal(event.ok,true,JSON.stringify(event));assert.equal(event.event,"listening");assert.equal(event.fingerprint,fingerprint);
  return {base:"http://"+event.address,stop};
 }catch(e){await stop();throw e;}
}
async function adopt(f){
 const suffix=randomUUID().replaceAll("-","").slice(0,20);
 const src="aip_src_"+suffix,schema="aip_deploy_"+suffix,infra=infraName(schema);
 const config=join(f.dir,"adopt.json"),mapping=join(f.dir,"mapping.json");
 const settings={...JSON.parse(readFileSync(f.configPath,"utf8")),schema};
 assert.equal(psql("SELECT count(*) FROM pg_namespace WHERE nspname IN ('"+src+"','"+schema+"','"+infra+"')"),"0");
 let created=false,attempted=false,primary,peer;
 const cleanup=async()=>{await peer?.stop();await primary?.stop();if(attempted)psql("DROP SCHEMA IF EXISTS "+schema+" CASCADE; DROP SCHEMA IF EXISTS "+infra+" CASCADE");if(created)psql("DROP SCHEMA "+src+" CASCADE");};
 const structure=()=>JSON.parse(psql("SELECT json_build_object('columns',(SELECT json_agg(json_build_array(table_name,column_name,data_type,is_nullable,column_default) ORDER BY table_name,column_name) FROM information_schema.columns WHERE table_schema='"+src+"'),'constraints',(SELECT json_agg(pg_get_constraintdef(c.oid) ORDER BY r.relname,c.conname) FROM pg_constraint c JOIN pg_class r ON r.oid=c.conrelid JOIN pg_namespace n ON n.oid=r.relnamespace WHERE n.nspname='"+src+"'))"));
 try{
  psql("BEGIN; CREATE SCHEMA "+src+"; CREATE TABLE "+src+".analyst(id bigint PRIMARY KEY); CREATE TABLE "+src+".station(id bigint PRIMARY KEY,label text NOT NULL); CREATE TABLE "+src+".reading(id bigint PRIMARY KEY,station_id bigint NOT NULL REFERENCES "+src+".station(id),category text NOT NULL,observed timestamp with time zone NOT NULL,amount numeric(8,2)); "+seed.replaceAll("${S}",src)+" COMMIT;");
  created=true;
  const baseline=structure();
  writeFileSync(config,JSON.stringify(settings));
  const aip=(...args)=>JSON.parse(run(binary,["service",...args],{cwd:f.dir}));
  assert.equal(aip("introspect","--config",config,"--source-schema",src,"--out",join(f.dir,"adopt-draft.aip"),"--mapping-out",mapping).ok,true);
  writeFileSync(config,JSON.stringify({...settings,external_mapping:mapping}));
  const plan=aip("adopt-external",f.appPath,"--config",config);
  assert.deepEqual(plan.businessDDL,[]);attempted=true;
  assert.equal(aip("adopt-external",f.appPath,"--config",config,"--apply",plan.digest).ok,true);
  assert.equal(aip("provision","--config",config).ok,true);
  assert.equal(aip("principal","--config",config,"bind","--subject","analyst","--actor","1").ok,true);
  assert.deepEqual(structure(),baseline);
  primary=await launch(f.appPath,config,f.fingerprint);
  return {src,schema,infra,base:primary.base,dir:f.dir,tokens:f.tokens,structureUnchanged:()=>assert.deepEqual(structure(),baseline),
   restart:async()=>{await primary.stop();primary=await launch(f.appPath,config,f.fingerprint);return primary.base;},cleanup};
 }catch(e){await cleanup();throw e;}
}
for(const wire of ["decimal","safe"])for(const profile of ["managed","adopted"])test("ordinary cross-profile analytics workflow "+profile+" ("+wire+")",{timeout:120000},async()=>{
 const f=await startFixture({definition,seed,wire,actors:{analyst:1},sdkImport:sdkEntry,serve:profile==="managed"});
 let env,cleanup=async()=>{};
 try{
  if(profile==="adopted"){env=await adopt(f);cleanup=env.cleanup;}
  else env={src:f.schema,schema:f.schema,infra:infraName(f.schema),base:f.base,dir:f.dir,tokens:f.tokens,structureUnchanged:()=>{}};
  const src=env.src,id=n=>wire==="safe"?n:String(n),client=await tsClient(env,"analyst");
  const parent={read:"Station",select:["id","label","total","mean",{readings:{select:["id","amount"],limit:1}}],sort:[{field:"id"}]};
  const windowOptions={window:["running","moving"],select:["id","station","amount"]};
  const subsetOptions={...windowOptions,partition:{station:id(1)}};
  const parentOracle=()=>JSON.parse(psql("SELECT json_agg(json_build_object('id',s.id::text,'label',s.label,'total',a.total,'mean',a.mean,'readings',r.items) ORDER BY s.id) FROM "+src+".station s CROSS JOIN LATERAL (SELECT COALESCE(sum(amount),0)::numeric(14,2)::text total,avg(amount)::numeric(8,2)::text mean FROM "+src+".reading WHERE station_id=s.id)a CROSS JOIN LATERAL (SELECT COALESCE(json_agg(json_build_object('id',x.id::text,'amount',x.amount::text) ORDER BY x.id),'[]'::json) items FROM (SELECT id,amount FROM "+src+".reading WHERE station_id=s.id ORDER BY id LIMIT 1)x)r"));
  const reportOracle=()=>JSON.parse(psql("SELECT json_agg(json_build_object('group0',category,'group1',utc_day,'count',n,'sum',total) ORDER BY category,utc_day) FROM (SELECT category,(observed AT TIME ZONE 'UTC')::date::text AS utc_day,count(*) n,COALESCE(sum(amount),0)::numeric(38,2)::text total FROM "+src+".reading GROUP BY 1,2)q"));
  const windowOracle=only=>JSON.parse(psql("SELECT json_agg(json_build_object('id',id::text,'station',station_id::text,'amount',amount::text,'running',running,'moving',moving) ORDER BY station_id,observed,id) FROM (SELECT id,station_id,observed,amount,sum(amount) OVER (PARTITION BY station_id ORDER BY observed,id ROWS UNBOUNDED PRECEDING)::numeric(38,2)::text running,round(avg(amount) OVER (PARTITION BY station_id ORDER BY observed,id ROWS BETWEEN 1 PRECEDING AND CURRENT ROW),6)::numeric(38,6)::text moving FROM "+src+".reading"+(only?" WHERE station_id=1":"")+")q"));
  const idString=r=>{assert.equal(typeof r.id,wire==="safe"?"number":"string");return {...r,id:String(r.id)};};
  const parentCanonical=rows=>rows.map(r=>({...idString(r),readings:r.readings.map(idString)}));
  const windowCanonical=rows=>rows.map(r=>{assert.equal(typeof r.station,wire==="safe"?"number":"string");return {...idString(r),station:String(r.station)};});
  const all=async()=>{
   const expected={parent:parentOracle(),report:reportOracle(),window:windowOracle(false),subset:windowOracle(true)};
   assert.deepEqual(parentCanonical((await client.read(parent)).rows),expected.parent);
   assert.deepEqual((await client.report("Reading",{order:"dimensions"})).rows,expected.report);
   assert.deepEqual(windowCanonical((await client.window("Reading",windowOptions)).rows),expected.window);
   assert.deepEqual(windowCanonical((await client.window("Reading",subsetOptions)).rows),expected.subset);
   const py=pythonRun(env,`
q=json.loads(os.environ["QUERY"])
kind=int if binding.ID_WIRE=="safe-number-v13" else str
def ident(r):
 assert type(r["id"]) is kind
 return {**r,"id":str(r["id"])}
def window(r):
 assert type(r["station"]) is kind
 return {**ident(r),"station":str(r["station"])}
parent=[{**ident(r),"readings":[ident(c) for c in r["readings"]]} for r in binding.read_station(client,q["parent"])]
report=binding.report_reading(client,order="dimensions")
rows=[window(r) for r in binding.window_reading(client,**q["window"])]
subset=[window(r) for r in binding.window_reading(client,**q["subset"])]
print(json.dumps({"parent":parent,"report":report,"window":rows,"subset":subset}))
`,{token:"analyst",env:{QUERY:JSON.stringify({parent,window:windowOptions,subset:subsetOptions})}});
   assert.deepEqual(py,expected);return expected;
  };
  const before=await all();
  assert.deepEqual(before.parent.map(r=>[r.total,r.mean]),[["2.01","1.01"],["-5.00","-1.67"],["0.00",null]]);
  assert.deepEqual(before.window.slice(0,4).map(r=>[r.id,r.running,r.moving]),[["4",null,null],["1","1.00","1.000000"],["2","2.01","1.005000"],["3","2.01","1.010000"]]);
  assert.deepEqual(before.report,[{group0:"north",group1:"2026-12-31",count:1,sum:"0.00"},{group0:"north",group1:"2027-01-01",count:3,sum:"2.01"},{group0:"south",group1:"2026-12-31",count:1,sum:"-2.00"},{group0:"south",group1:"2027-01-01",count:3,sum:"-3.00"}]);
  const changed=await client.apply({apply:"Reading.revise",target:{ids:[id(1)]},values:{amount:"2.50"}},{key:"revise-reading"});
  assert.equal(changed.ok,true,JSON.stringify(changed));assert.deepEqual(changed.changed,[id(1)]);
  const after=await all();
  assert.deepEqual(after.parent.map(r=>[r.total,r.mean]),[["3.51","1.76"],["-5.00","-1.67"],["0.00",null]]);
  assert.deepEqual(after.window.slice(0,4).map(r=>[r.id,r.running,r.moving]),[["4",null,null],["1","2.50","2.500000"],["2","3.51","1.755000"],["3","3.51","1.010000"]]);
  assert.equal(after.report[1].sum,"3.51");assert.deepEqual(after.report.slice(2),before.report.slice(2));
  assert.equal(psql("SELECT count(*) FROM "+env.schema+".aip_idem"),"1");env.structureUnchanged();
  const patch=(transition,n,amount)=>({apply:"Reading."+transition,target:{ids:[id(n)]},values:{amount}});
  const invalid=await client.bundle({atomic:[patch("revise",1,"4.00"),patch("revisePresent",3,"0.50")]},{key:"atomic-revise"});
  assert.equal(invalid.ok,false,JSON.stringify(invalid));assert.equal(invalid.code,"WIRE.INVALID_STATE");
  assert.deepEqual(await all(),after,"late transaction refusal must not change any released result");
  assert.equal(psql("SELECT count(*) FROM "+env.schema+".aip_idem"),"1");
  const repaired=await client.bundle({atomic:[patch("revise",1,"4.00"),patch("revisePresent",2,"1.50")]},{key:"atomic-revise"});
  assert.equal(repaired.ok,true,JSON.stringify(repaired));assert.deepEqual(repaired.applied.map(x=>x.changed),[[id(1)],[id(2)]]);
  const committed=await all();
  assert.deepEqual(committed.parent.map(r=>[r.total,r.mean]),[["5.50","2.75"],["-5.00","-1.67"],["0.00",null]]);
  assert.deepEqual(committed.window.slice(0,4).map(r=>[r.id,r.running,r.moving]),[["4",null,null],["1","4.00","4.000000"],["2","5.50","2.750000"],["3","5.50","1.500000"]]);
  assert.equal(committed.report[1].sum,"5.50");assert.deepEqual(committed.report.slice(2),before.report.slice(2));
  assert.deepEqual(JSON.parse(psql("SELECT json_agg(key ORDER BY key) FROM "+env.schema+".aip_idem")),["atomic-revise","revise-reading"]);env.structureUnchanged();
  console.log(JSON.stringify({wire,profile,fingerprint:f.fingerprint,before,after,committed,changed:changed.changed,lateRollback:invalid.code}));
 }finally{try{await cleanup();}finally{await f.stop();}}
});
