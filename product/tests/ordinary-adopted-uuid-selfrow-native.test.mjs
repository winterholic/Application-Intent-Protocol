// Neutral existing adopted PostgreSQL duty handoff: physical UUID actors,
// distinct migration/runtime roles, declared selfRow, real generated SDKs.
import assert from "node:assert/strict";
import {spawn,spawnSync} from "node:child_process";
import {once} from "node:events";
import {createInterface} from "node:readline";
import {writeFileSync,readFileSync,mkdirSync,mkdtempSync,rmSync} from "node:fs";
import {createHash,generateKeyPairSync,randomUUID,sign} from "node:crypto";
import {tmpdir} from "node:os";
import {test} from "node:test";
import {requireTestDatabase,withUser} from "../test-support/postgres-guard.mjs";
import {join,resolve} from "node:path";
import {pythonRun,tsClient,sdkEntry} from "./final-support.mjs";
const root=resolve(import.meta.dirname,"../.."),bin=resolve(process.env.AIP_BIN??join(root,"target/debug/aip"));
const db=requireTestDatabase(),admin=db.raw;
const actors={operator:"10000000-0000-4000-8000-000000000001",recipient:"10000000-0000-4000-8000-000000000002",other:"10000000-0000-4000-8000-000000000003"};
const definition=`
resource Custodian { fields { id: Uuid } rows read when true }
actor Custodian
resource Station { fields { id: Id; label: Text } rows read when true }
resource Shift {
 fields { id: Id; custodian: Custodian; station: Station; occupied: Bool; releasable: Bool }
 rows read when true
 unique custodian,station
 transition take { allow true; from occupied = false; to occupied = true }
 transition release { allow custodian = actor and releasable = true; from occupied = true; to occupied = false }
 expose apply take { target id; bulk maxRows 3 }
 expose apply release { target id; bulk maxRows 3 }
 expose compose { bulk maxRows 3; sameScope station; transitions take,release; selfRow custodian by station }
 expose read { select id,custodian,station,occupied,releasable; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
}
`;
for(const wire of ["decimal","safe"])test("ordinary adopted UUID actor selfRow with restricted runtime "+wire,{timeout:120000},async()=>{
 const here=mkdtempSync(join(tmpdir(),"aip-adopted-selfrow-")),suffix=randomUUID().replaceAll("-","").slice(0,20);
 const source="aip_src_"+suffix,schema="aip_deploy_"+suffix,infra="aip_infra_"+createHash("sha256").update(schema).digest("hex").slice(0,52),runtime="aip_rt_"+suffix,migrator="aip_mig_"+suffix;
 const app=join(here,"handoff.aip"),config=join(here,"service.json"),mapping=join(here,"mapping.json"),draft=join(here,"draft.aip");
 assert.match(db.dbname,/^aip_test_[a-z0-9_]+$/);
 const env={AIP_EXTERNAL_RUNTIME:withUser(admin,runtime),AIP_EXTERNAL_MIGRATE:withUser(admin,migrator)};
 function run(cmd,args,extra={}){const r=spawnSync(cmd,args,{cwd:here,env:{...process.env,...extra},encoding:"utf8",timeout:60000});assert.equal(r.status,0,r.stdout+"\n"+r.stderr);return r.stdout.trim();}
 const sql=stmt=>run("psql",["-X","-Atq","-v","ON_ERROR_STOP=1","-d",admin,"-c",stmt]);
 const aip=(...args)=>JSON.parse(run(bin,["service",...args],env));
 let child,lines,ownsSource=false,ownsDeployment=false;
 async function stop(){if(child&&child.exitCode===null&&child.signalCode===null){const ended=once(child,"exit");child.kill("SIGTERM");await ended;}lines?.close();child=null;}
 async function serve(){child=spawn(bin,["service","serve",app,"--config",config],{cwd:here,env:{...process.env,...env},stdio:["ignore","pipe","pipe"]});let stderr="";child.stderr.on("data",c=>stderr+=c);lines=createInterface({input:child.stdout});const event=await Promise.race([once(lines,"line").then(([line])=>JSON.parse(line)),once(child,"exit").then(()=>{throw Error(stderr)}),new Promise((_,reject)=>setTimeout(()=>reject(Error("startup "+stderr)),20000).unref())]);assert.equal(event.event,"listening",JSON.stringify(event));return "http://"+event.address;}
 try{
  assert.equal(sql(`SELECT count(*) FROM pg_namespace WHERE nspname IN ('${source}','${schema}','${infra}')`),"0");
  assert.equal(sql(`SELECT count(*) FROM pg_roles WHERE rolname IN ('${runtime}','${migrator}')`),"0");
  sql(`BEGIN;
CREATE ROLE ${runtime} LOGIN;
CREATE ROLE ${migrator} LOGIN;
GRANT CONNECT ON DATABASE ${db.dbname} TO ${runtime},${migrator}; GRANT CREATE ON DATABASE ${db.dbname} TO ${migrator};
CREATE SCHEMA ${source};
CREATE TABLE ${source}.custodian(id uuid PRIMARY KEY);
CREATE TABLE ${source}.station(id bigint PRIMARY KEY,label text NOT NULL);
CREATE TABLE ${source}.shift(id bigint PRIMARY KEY,custodian_id uuid NOT NULL REFERENCES ${source}.custodian(id),station_id bigint NOT NULL REFERENCES ${source}.station(id),occupied boolean NOT NULL,releasable boolean NOT NULL,UNIQUE(custodian_id,station_id));
INSERT INTO ${source}.custodian VALUES('${actors.operator}'),('${actors.recipient}'),('${actors.other}');
INSERT INTO ${source}.station VALUES(1,'north'),(2,'south'),(3,'east'),(4,'west'),(5,'spare-a'),(6,'spare-b'),(7,'calibrating');
INSERT INTO ${source}.shift VALUES ${[1,2,3,5,6,7].flatMap(n=>[`(${n*10+1},'${actors.operator}',${n},true,${n!==7})`,`(${n*10+2},'${actors.recipient}',${n},false,true)`]).concat([`(42,'${actors.recipient}',4,false,true)`]).join(",")};
GRANT USAGE ON SCHEMA ${source} TO ${runtime},${migrator};
GRANT SELECT ON ALL TABLES IN SCHEMA ${source} TO ${runtime},${migrator};
GRANT UPDATE(id) ON ${source}.custodian,${source}.station TO ${runtime};
GRANT UPDATE(occupied) ON ${source}.shift TO ${runtime};
COMMIT;`);
  ownsSource=true;
  const structure=()=>JSON.parse(sql(`SELECT json_build_object('columns',(SELECT json_agg(json_build_array(table_name,column_name,data_type,column_default,is_nullable) ORDER BY table_name,column_name) FROM information_schema.columns WHERE table_schema='${source}'),'constraints',(SELECT json_agg(json_build_array(r.relname,pg_get_constraintdef(c.oid)) ORDER BY r.relname,pg_get_constraintdef(c.oid)) FROM pg_constraint c JOIN pg_class r ON r.oid=c.conrelid JOIN pg_namespace n ON n.oid=r.relnamespace WHERE n.nspname='${source}'),'owners',(SELECT json_agg(json_build_array(c.relname,pg_get_userbyid(c.relowner)) ORDER BY c.relname) FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='${source}' AND c.relkind='r'))`));
  const physical=structure();
  const grants=()=>JSON.parse(sql(`SELECT json_build_array(has_schema_privilege('${runtime}','${source}','CREATE'),has_database_privilege('${runtime}',current_database(),'CREATE'),has_table_privilege('${runtime}','${source}.shift','INSERT'),has_table_privilege('${runtime}','${source}.shift','DELETE'),has_column_privilege('${runtime}','${source}.shift','occupied','UPDATE'),has_column_privilege('${runtime}','${source}.shift','releasable','UPDATE'),has_column_privilege('${runtime}','${source}.custodian','id','UPDATE'),has_column_privilege('${runtime}','${source}.station','id','UPDATE'),has_column_privilege('${runtime}','${source}.station','label','UPDATE'),has_schema_privilege('${migrator}','${source}','CREATE'),has_column_privilege('${migrator}','${source}.shift','occupied','UPDATE'),(SELECT rolsuper OR rolbypassrls FROM pg_roles WHERE rolname='${runtime}'))`));
  const privileges=[false,false,false,false,true,false,true,true,false,false,false,false];assert.deepEqual(grants(),privileges);
  const {privateKey,publicKey}=generateKeyPairSync("rsa",{modulusLength:2048});const jwk=publicKey.export({format:"jwk"});Object.assign(jwk,{kid:"adopted-shift",use:"sig",alg:"RS256",key_ops:["verify"]});writeFileSync(join(here,"jwks.json"),JSON.stringify({keys:[jwk]}));
  const encode=x=>Buffer.from(JSON.stringify(x)).toString("base64url"),tokens={};for(const subject of [...Object.keys(actors),"unbound"]){const now=Math.floor(Date.now()/1000),msg=encode({alg:"RS256",kid:jwk.kid,typ:"at+jwt"})+"."+encode({iss:"https://issuer.example",aud:"aip-api",sub:subject,iat:now,nbf:now,exp:now+600});tokens[subject]=msg+"."+sign("RSA-SHA256",Buffer.from(msg),privateKey).toString("base64url");}
  const settings={schema,database_url_env:"AIP_EXTERNAL_RUNTIME",migrate_database_url_env:"AIP_EXTERNAL_MIGRATE",listen:"127.0.0.1:0",wire,auth:{issuer:"https://issuer.example",audience:"aip-api",jwks:{kind:"file",path:join(here,"jwks.json")}}};writeFileSync(config,JSON.stringify(settings));
  const scan=aip("introspect","--config",config,"--source-schema",source,"--out",draft,"--mapping-out",mapping);assert.equal(scan.ok,true);
  assert.match(readFileSync(draft,"utf8"),/id: Uuid/u);
  writeFileSync(app,definition);writeFileSync(config,JSON.stringify({...settings,external_mapping:mapping}));
  assert.equal(aip("check",app).ok,true);
  const plan=aip("adopt-external",app,"--config",config);assert.deepEqual(plan.businessDDL,[]);
  ownsDeployment=true;assert.equal(aip("adopt-external",app,"--config",config,"--apply",plan.digest).ok,true);
  assert.equal(aip("provision","--config",config).ok,true);
  sql(`GRANT USAGE ON SCHEMA ${schema},${infra} TO ${runtime}; GRANT SELECT,INSERT,UPDATE,DELETE ON ALL TABLES IN SCHEMA ${schema},${infra} TO ${runtime}; GRANT USAGE,SELECT ON ALL SEQUENCES IN SCHEMA ${schema},${infra} TO ${runtime}; REVOKE UPDATE,DELETE,TRUNCATE ON ${infra}.aip_audit FROM ${runtime};`);
  assert.deepEqual(grants(),privileges);assert.deepEqual(structure(),physical);
  for(const [subject,actor] of Object.entries(actors))assert.equal(aip("principal","--config",config,"bind","--subject",subject,"--actor",actor).ok,true);
  const preflight=aip("preflight",app,"--config",config,"--live");assert.equal(preflight.ok,true,JSON.stringify(preflight.blocking));
  const fingerprint=aip("gen",app,"--wire",wire,"--out",join(here,"binding.ts"),"--sdk-import",sdkEntry).fingerprint;
  assert.equal(aip("gen",app,"--wire",wire,"--lang","python","--out",join(here,"binding.py")).fingerprint,fingerprint);
  let base=await serve();const f={dir:here,base,tokens,fingerprint};
  const post=async (q,key,subject="operator")=>fetch(base+"/apply",{method:"POST",headers:{"content-type":"application/json",authorization:"Bearer "+tokens[subject],"x-aip-contract":fingerprint},body:JSON.stringify({key,request:q})}).then(r=>r.json());
  const client=await tsClient(f,"operator"),id=n=>wire==="safe"?n:String(n);
  const q={read:"Shift",select:["id","custodian","station","occupied","releasable"],sort:[{field:"id"}]};
  const canon=rs=>rs.map(r=>[String(r.id),r.custodian,String(r.station),r.occupied,r.releasable]);
  const state=()=>JSON.parse(sql(`SELECT json_build_object('rows',(SELECT json_agg(json_build_array(id::text,custodian_id::text,station_id::text,occupied,releasable) ORDER BY id) FROM ${source}.shift),'journal',(SELECT COALESCE(json_agg(key ORDER BY key),'[]'::json) FROM ${schema}.aip_idem),'audit',(SELECT count(*) FROM ${infra}.aip_audit))`));
  assert.equal((await client.session()).actorId,actors.operator);const expected=state();assert.equal(expected.audit,0);assert.deepEqual(canon((await client.read(q)).rows),expected.rows);
  const compose=ns=>({compose:"Shift",targets:{ids:ns.map(id)},steps:[{transition:"take"},{transition:"release",on:"self"}]});
  const pyCompose=(req,key)=>pythonRun(f,`
q=json.loads(os.environ["REQUEST"])
print(json.dumps(client.compose(q["compose"],q["targets"]["ids"],q["steps"],key=os.environ["KEY"])))
`,{token:"operator",env:{REQUEST:JSON.stringify(req),KEY:key}});
  const receipts=[];
  for(const [n,transport] of [[1,"raw"],[2,"typescript"],[3,"python"]]){
   const request=compose([n*10+2]),key="handoff-"+transport;
   const result=transport==="raw"?await post(request,key):transport==="typescript"?await client.compose(request,{key}):pyCompose(request,key);
   assert.equal(result.ok,true,JSON.stringify(result));assert.deepEqual(result.applied,[{changed:[id(n*10+2)],unchanged:[]},{changed:[id(n*10+1)],unchanged:[]}]);
   expected.rows.find(r=>r[0]===String(n*10+1))[3]=false;expected.rows.find(r=>r[0]===String(n*10+2))[3]=true;expected.journal.push(key);expected.journal.sort();expected.audit+=2;
   assert.deepEqual(state(),expected);const replay=await client.compose(request,{key});assert.equal(replay.replayed,true);assert.deepEqual(replay.applied,result.applied);assert.deepEqual(state(),expected);receipts.push(result.applied);
  }
  for(const [key,targets,subject,code] of [["missing",[42],"operator","WIRE.MISSING_TARGET"],["other-missing",[42],"other","WIRE.MISSING_TARGET"],["unbound",[42],"unbound","WIRE.UNAUTHENTICATED"],["mixed-scope",[52,62],"operator","WIRE.NOT_SAME_SCOPE"],["late-deny",[72],"operator","WIRE.FORBIDDEN"]]){
   const result=await post(compose(targets),key,subject);assert.equal(result.ok,false,JSON.stringify(result));assert.equal(result.code,code);assert.deepEqual(state(),expected);
  }
  const recipient=await tsClient(f,"recipient");assert.equal((await recipient.session()).actorId,actors.recipient);
  const reverse=await recipient.compose(compose([11]),{key:"reverse"});assert.equal(reverse.ok,true,JSON.stringify(reverse));assert.deepEqual(reverse.applied,[{changed:[id(11)],unchanged:[]},{changed:[id(12)],unchanged:[]}]);
  expected.rows.find(r=>r[0]==="11")[3]=true;expected.rows.find(r=>r[0]==="12")[3]=false;expected.journal.push("reverse");expected.journal.sort();expected.audit+=2;assert.deepEqual(state(),expected);
  await stop();base=await serve();f.base=base;
  const replay=pyCompose(compose([32]),"handoff-python");assert.equal(replay.replayed,true);assert.deepEqual(replay.applied,receipts[2]);assert.deepEqual(state(),expected);
  const latest=await tsClient(f,"operator");assert.deepEqual(canon((await latest.read(q)).rows),expected.rows);assert.deepEqual(grants(),privileges);assert.deepEqual(structure(),physical);
  console.log(JSON.stringify({wire,preflight:preflight.ok,businessDDL:plan.businessDDL,privileges,receipts,sql:expected,restartReplay:true}));
 }finally{
  await stop();
  try{if(ownsDeployment)sql(`DROP SCHEMA IF EXISTS ${schema} CASCADE; DROP SCHEMA IF EXISTS ${infra} CASCADE`);}
  finally{try{if(ownsSource)sql(`DROP SCHEMA ${source} CASCADE; REVOKE CONNECT ON DATABASE ${db.dbname} FROM ${runtime},${migrator}; REVOKE CREATE ON DATABASE ${db.dbname} FROM ${migrator}; DROP ROLE ${runtime},${migrator}`);}
  finally{rmSync(here,{recursive:true,force:true});}}
 }
});
