// DATA-02: a representative three-edge ordinary to-one traversal and a leaf
// Decimal release. Profiles run against actual PostgreSQL; no new policy,
// grammar, reverse nested traversal, or adapter behavior.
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
 fields { id: Id; label: Text; opened: Date }
 rows read when true
 aggregate total: Decimal(12,2) { source Sample; sourceAccess everyone(actor); groupKey station; callerFilter none; rowOutput none; release sum(amount) }
 aggregate mean: Decimal(6,2)? { source Sample; sourceAccess everyone(actor); groupKey station; callerFilter none; rowOutput none; release avg(amount) }
 expose read { select id,label,opened,total,mean; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
}
resource Depot {
 fields { id: Id; label: Text; station: Station? }
 rows read when true
 transition reroute { from true; allow true; patch station }
 expose apply reroute { target id; bulk maxRows 1 }
 expose read { select id,label,station; traverse station { select id,label,opened,total,mean }; sort id; budget { rows 20; depth 2; deadline 2s; cost 1000 } }
}
resource District {
 fields { id: Id; label: Text; depot: Depot? }
 rows read when true
 expose read { select id,label,depot; traverse depot { select id,label,station }; sort id; budget { rows 20; depth 3; deadline 2s; cost 1500 } }
}
resource Route {
 fields { id: Id; label: Text; priority: Int(0..9); district: District? }
 rows read when true
 expose read { select id,label,priority,district; traverse district { select id,label,depot }; sort priority,id; budget { rows 20; depth 4; deadline 2s; cost 3000; cursor } }
}
resource Sample {
 fields { id: Id; station: Station; amount: Decimal(6,2)? }
 rows read when true
 transition revise { from true; allow true; patch amount }
 expose apply revise { target id; bulk maxRows 1 }
 expose read { select id,amount; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
}
`;
const seed="INSERT INTO ${S}.analyst(id) VALUES(1); "+
"INSERT INTO ${S}.station(id,label,opened) VALUES (1,'weather observatory','2026-03-14'),(2,'quiet station','2026-04-01'),(3,'empty station','2026-05-01'); "+
"INSERT INTO ${S}.depot(id,label,station_id) VALUES (1,'north depot',1),(2,'east depot',NULL),(3,'south depot',2),(4,'west depot',3); "+
"INSERT INTO ${S}.district(id,label,depot_id) VALUES (1,'north district',1),(2,'river district',NULL),(3,'east district',2),(4,'south district',3),(5,'west district',4); "+
"INSERT INTO ${S}.route(id,label,priority,district_id) VALUES (1,'route north',2,1),(2,'route unassigned',1,NULL),(3,'route river',2,2),(4,'route east',1,3),(5,'route south',3,4),(6,'route west',2,5),(7,'route north alternate',3,1); "+
"INSERT INTO ${S}.sample(id,station_id,amount) VALUES (1,1,2.00),(2,1,2.01),(3,1,NULL),(4,2,NULL);";
const db=requireTestDatabase().raw;
const infraName=s=>"aip_infra_"+createHash("sha256").update(s).digest("hex").slice(0,52);
after(cleanupTemp);
async function launch(app,config,fingerprint){
 const child=spawn(binary,["service","serve",app,"--config",config],{cwd:root,env:{...process.env,AIP_TEST_DATABASE:db},stdio:["ignore","pipe","pipe"]});
 let out="",err="";child.stdout.setEncoding("utf8");child.stderr.setEncoding("utf8");child.stderr.on("data",c=>err+=c);
 const stop=async()=>{if(child.exitCode===null&&child.signalCode===null){const ended=once(child,"exit");child.kill("SIGTERM");await ended;}};
 try{
  const event=await new Promise((res,rej)=>{const t=setTimeout(()=>rej(Error("service start timeout "+err)),20000);child.stdout.on("data",c=>{out+=c;const i=out.indexOf("\n");if(i>=0){clearTimeout(t);try{res(JSON.parse(out.slice(0,i)));}catch(e){rej(e);}}});child.once("error",e=>{clearTimeout(t);rej(e);});child.once("exit",c=>{clearTimeout(t);rej(Error("service exit "+c+" "+err));});});
  assert.equal(event.ok,true,JSON.stringify(event));assert.equal(event.event,"listening");assert.equal(event.fingerprint,fingerprint);
  return {base:"http://"+event.address,stop};
 }catch(e){await stop();throw e;}
}
async function adopt(f){
 const suffix=randomUUID().replaceAll("-","").slice(0,20),src="aip_src_"+suffix,schema="aip_deploy_"+suffix,infra=infraName(schema),config=join(f.dir,"adopt.json"),mapping=join(f.dir,"mapping.json");
 const settings={...JSON.parse(readFileSync(f.configPath,"utf8")),schema};
 assert.equal(psql("SELECT count(*) FROM pg_namespace WHERE nspname IN ('"+src+"','"+schema+"','"+infra+"')"),"0");
 let created=false,attempted=false,primary;
 const cleanup=async()=>{await primary?.stop();if(attempted)psql("DROP SCHEMA IF EXISTS "+schema+" CASCADE; DROP SCHEMA IF EXISTS "+infra+" CASCADE");if(created)psql("DROP SCHEMA "+src+" CASCADE");};
 const structure=()=>JSON.parse(psql("SELECT json_build_object('columns',(SELECT json_agg(json_build_array(table_name,column_name,data_type,is_nullable,column_default,numeric_precision,numeric_scale) ORDER BY table_name,column_name) FROM information_schema.columns WHERE table_schema='"+src+"'),'constraints',(SELECT json_agg(pg_get_constraintdef(c.oid) ORDER BY r.relname,c.conname) FROM pg_constraint c JOIN pg_class r ON r.oid=c.conrelid JOIN pg_namespace n ON n.oid=r.relnamespace WHERE n.nspname='"+src+"'))"));
 try{
  const create="CREATE TABLE "+src+".analyst(id bigint PRIMARY KEY); "+
  "CREATE TABLE "+src+".station(id bigint PRIMARY KEY,label text NOT NULL,opened date NOT NULL); "+
  "CREATE TABLE "+src+".depot(id bigint PRIMARY KEY,label text NOT NULL,station_id bigint REFERENCES "+src+".station(id)); "+
  "CREATE TABLE "+src+".district(id bigint PRIMARY KEY,label text NOT NULL,depot_id bigint REFERENCES "+src+".depot(id)); "+
  "CREATE TABLE "+src+".route(id bigint PRIMARY KEY,label text NOT NULL,priority bigint NOT NULL,district_id bigint REFERENCES "+src+".district(id)); "+
  "CREATE TABLE "+src+".sample(id bigint PRIMARY KEY,station_id bigint NOT NULL REFERENCES "+src+".station(id),amount numeric(6,2)); ";
  psql("BEGIN; CREATE SCHEMA "+src+"; "+create+seed.replaceAll("${S}",src)+" COMMIT;");created=true;
  const baseline=structure();writeFileSync(config,JSON.stringify(settings));
  const aip=(...args)=>JSON.parse(run(binary,["service",...args],{cwd:f.dir}));
  assert.equal(aip("introspect","--config",config,"--source-schema",src,"--out",join(f.dir,"adopt-draft.aip"),"--mapping-out",mapping).ok,true);
  writeFileSync(config,JSON.stringify({...settings,external_mapping:mapping}));
  const plan=aip("adopt-external",f.appPath,"--config",config);assert.deepEqual(plan.businessDDL,[]);attempted=true;
  assert.equal(aip("adopt-external",f.appPath,"--config",config,"--apply",plan.digest).ok,true);
  assert.equal(aip("provision","--config",config).ok,true);
  assert.equal(aip("principal","--config",config,"bind","--subject","analyst","--actor","1").ok,true);
  assert.deepEqual(structure(),baseline);
  primary=await launch(f.appPath,config,f.fingerprint);
  return {src,schema,infra,base:primary.base,dir:f.dir,tokens:f.tokens,structureUnchanged:()=>assert.deepEqual(structure(),baseline),cleanup};
 }catch(e){await cleanup();throw e;}
}
for(const wire of ["decimal","safe"])for(const profile of ["managed","adopted"])test("ordinary depth-four affiliation projection "+profile+" ("+wire+")",{timeout:120000},async()=>{
 const f=await startFixture({definition,seed,wire,actors:{analyst:1},sdkImport:sdkEntry,serve:profile==="managed"});
 let env,cleanup=async()=>{};
 try{
  if(profile==="adopted"){env=await adopt(f);cleanup=env.cleanup;}
  else env={src:f.schema,schema:f.schema,infra:infraName(f.schema),base:f.base,dir:f.dir,tokens:f.tokens,structureUnchanged:()=>{}};
  const src=env.src,id=n=>wire==="safe"?n:String(n),client=await tsClient(env,"analyst");
  const query={read:"Route",select:["id","label","priority",{district:{select:["id","label",{depot:{select:["id","label",{station:{select:["id","label","opened","total","mean"]}}]}}]}}],sort:[{field:"priority",dir:"asc"},{field:"id",dir:"asc"}],limit:2};
  const oracle=()=>JSON.parse(psql("SELECT json_agg(json_build_object('id',r.id::text,'label',r.label,'priority',r.priority,'district',CASE WHEN d.id IS NULL THEN NULL ELSE json_build_object('id',d.id::text,'label',d.label,'depot',CASE WHEN p.id IS NULL THEN NULL ELSE json_build_object('id',p.id::text,'label',p.label,'station',CASE WHEN s.id IS NULL THEN NULL ELSE json_build_object('id',s.id::text,'label',s.label,'opened',s.opened::text,'total',a.total,'mean',a.mean) END) END) END) ORDER BY r.priority,r.id) FROM "+src+".route r LEFT JOIN "+src+".district d ON r.district_id=d.id LEFT JOIN "+src+".depot p ON d.depot_id=p.id LEFT JOIN "+src+".station s ON p.station_id=s.id CROSS JOIN LATERAL (SELECT COALESCE(sum(amount),0)::numeric(12,2)::text total,avg(amount)::numeric(6,2)::text mean FROM "+src+".sample WHERE station_id=s.id)a"));
  const norm=(row,key)=>{if(row===null)return null;assert.equal(typeof row.id,wire==="safe"?"number":"string");return {...row,id:String(row.id),...(key?{[key]:norm(row[key],({district:"depot",depot:"station"})[key])}:{})};};
  const canonical=rows=>rows.map(r=>norm(r,"district"));
  const walk=async()=>{
   let q=query;const rows=[];for(let i=0;i<5;i++){const page=(await client.read(q)).rows;rows.push(...page);if(page.length<2)break;const last=page.at(-1);q={...query,after:{priority:last.priority,id:last.id}};}
   return canonical(rows);
  };
  const pyWalk=()=>pythonRun(env,`
q=json.loads(os.environ["QUERY"])
rows=[]
kind=int if binding.ID_WIRE=="safe-number-v13" else str
def norm(row,key=None):
 if row is None: return None
 assert type(row["id"]) is kind
 r={**row,"id":str(row["id"])}
 if key: r[key]=norm(row[key],{"district":"depot","depot":"station"}.get(key))
 return r
for _ in range(5):
 page=binding.read_route(client,q)
 rows.extend(norm(x,"district") for x in page)
 if len(page)<2: break
 last=page[-1]
 q={**q,"after":{"priority":last["priority"],"id":last["id"]}}
print(json.dumps(rows))
`,{token:"analyst",env:{QUERY:JSON.stringify(query)}});
  const before=oracle();assert.deepEqual(before.map(r=>r.id),["2","4","1","3","6","5","7"]);
  assert.equal(before[0].district,null);assert.equal(before[1].district.depot.station,null);assert.equal(before[3].district.depot,null);
  assert.deepEqual(before[2].district.depot.station,{id:"1",label:"weather observatory",opened:"2026-03-14",total:"4.01",mean:"2.01"});
  assert.deepEqual([before[4].district.depot.station.total,before[4].district.depot.station.mean,before[5].district.depot.station.total,before[5].district.depot.station.mean],["0.00",null,"0.00",null]);
  assert.deepEqual(await walk(),before);assert.deepEqual(pyWalk(),before);
  const warm={...query,after:{id:id(4),priority:1}};
  const initial=await client.read(warm),cached=await client.read(warm);assert.equal(cached.cached,true);
  assert.deepEqual(canonical(initial.rows),before.slice(2,4));
  const change=await client.apply({apply:"Sample.revise",target:{ids:[id(1)]},values:{amount:"5.00"}},{key:"revise-sample"});
  assert.equal(change.ok,true,JSON.stringify(change));assert.deepEqual(change.changed,[id(1)]);
  const expected=oracle();assert.equal(expected[2].district.depot.station.total,"7.01");assert.equal(expected[6].district.depot.station.mean,"3.51");
  const current=await client.read(warm);assert.equal(current.cached,false,"dependent nested aggregate projection must invalidate after same-client source mutation");
  assert.deepEqual(canonical(current.rows),expected.slice(2,4));
  assert.deepEqual(await walk(),expected);assert.deepEqual(pyWalk(),expected);
  assert.equal(psql("SELECT count(*) FROM "+env.schema+".aip_idem"),"1");
  // An intermediate reference reassignment is a different dependency than
  // changing the aggregate source. The previously null leaf becomes an
  // existing station without changing a root Route row.
  await client.read(query);assert.equal((await client.read(query)).cached,true);
  const rerouted=await client.apply({apply:"Depot.reroute",target:{ids:[id(2)]},values:{station:id(1)}},{key:"reroute-depot"});
  assert.equal(rerouted.ok,true,JSON.stringify(rerouted));assert.deepEqual(rerouted.changed,[id(2)]);
  const changedTopology=oracle(),fresh=await client.read(query);
  assert.equal(fresh.cached,false,"dependent depth-four projection must invalidate after intermediate-reference mutation");
  assert.deepEqual(changedTopology[1].district.depot.station,changedTopology[2].district.depot.station);
  assert.deepEqual(canonical(fresh.rows),changedTopology.slice(0,2));
  assert.deepEqual(await walk(),changedTopology);assert.deepEqual(pyWalk(),changedTopology);
  assert.equal(psql("SELECT count(*) FROM "+env.schema+".aip_idem"),"2");env.structureUnchanged();
  console.log(JSON.stringify({wire,profile,before,after:expected,rerouted:changedTopology,releasedSourceMutationInvalidated:true,intermediateMutationInvalidated:true}));
 }finally{try{await cleanup()}finally{await f.stop();}}
});
