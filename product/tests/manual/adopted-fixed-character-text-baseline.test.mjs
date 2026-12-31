// Decision evidence only: existing adopted fixed-width PostgreSQL character
// and logical Text have different native padding/equality domains.
import assert from "node:assert/strict";
import {spawn,spawnSync} from "node:child_process";
import {once} from "node:events";
import {createInterface} from "node:readline";
import {writeFileSync,readFileSync,mkdirSync,mkdtempSync,rmSync} from "node:fs";
import {randomUUID,createHash} from "node:crypto";
import {tmpdir} from "node:os";
import {test} from "node:test";
import {requireTestDatabase} from "../../test-support/postgres-guard.mjs";
import {join,resolve} from "node:path";
import {pythonRun,tsClient} from "../final-support.mjs";
const root=resolve(import.meta.dirname,"../../..");
const bin=resolve(process.env.AIP_BIN??join(root,"target/debug/aip"));
const dsn=requireTestDatabase().raw;
const definition=`
resource Maker { fields { id: Id } }
actor Maker
resource Label {
 fields { id: Id; title: Text(1..3) }
 rows read when true
 expose create { allow true; fields title }
 expose read { select id,title; filter title.eq,title.contains; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
}
resource Draft {
 fields { id: Id; title: Text; label: Label; done: Bool }
 rows read when true
 transition revise { from done = false; allow true; to done = true; update Label where id = this.label { title = this.title } }
 expose apply revise { target id; bulk maxRows 1 }
}
`;
for(const wire of ["decimal","safe"])test("ordinary adopted fixed-character Text baseline ("+wire+")",{timeout:120000},async()=>{
 const here=mkdtempSync(join(tmpdir(),"aip-char-domain-")),suffix=randomUUID().replaceAll("-","").slice(0,20);
 const env={AIP_DEFAULT_TEST_DB:dsn},source="aip_src_"+suffix,schema="aip_deploy_"+suffix,infra="aip_infra_"+createHash("sha256").update(schema).digest("hex").slice(0,52);
 const config=join(here,"service.json"),app=join(here,"labels.aip"),mapping=join(here,"mapping.json");
 function run(cmd,args,extra={}){const r=spawnSync(cmd,args,{cwd:here,env:{...process.env,...extra},encoding:"utf8",timeout:60000});assert.equal(r.status,0,r.stdout+"\n"+r.stderr);return r.stdout.trim();}
 const sql=stmt=>run("psql",["-X","-Atq","-v","ON_ERROR_STOP=1","-d",dsn,"-c",stmt]);
 const aip=(...args)=>JSON.parse(run(bin,["service",...args],env));
 let server,lines,createdSource=false,deploymentAttempted=false;
 try{
  writeFileSync(app,definition);
  assert.equal(sql(`SELECT count(*) FROM pg_namespace WHERE nspname IN ('${source}','${schema}','${infra}')`),"0");
  sql(`BEGIN; CREATE SCHEMA ${source};
    CREATE TABLE ${source}.maker(id bigint PRIMARY KEY);
    CREATE TABLE ${source}.label(id bigserial PRIMARY KEY,title character(3) NOT NULL);
    CREATE TABLE ${source}.draft(id bigint PRIMARY KEY,title text NOT NULL,label_id bigint NOT NULL REFERENCES ${source}.label(id),done boolean NOT NULL);
    INSERT INTO ${source}.maker VALUES(1);
    INSERT INTO ${source}.label(id,title) VALUES(100,'old');
    INSERT INTO ${source}.draft VALUES(1,'x ',100,false);
    COMMIT;`);
  createdSource=true;
  const structure=()=>JSON.parse(sql(`SELECT json_agg(json_build_array(table_name,column_name,data_type,character_maximum_length,column_default,is_nullable) ORDER BY table_name,column_name) FROM information_schema.columns WHERE table_schema='${source}'`));
  const initial=structure();
  const idp=join(here,"idp");mkdirSync(idp,{recursive:true});
  const token=run(process.execPath,[join(root,"product/tools/dev-jwt.mjs"),"--dir",idp,"--subject","maker"]);
  const settings={schema,database_url_env:"AIP_DEFAULT_TEST_DB",listen:"127.0.0.1:0",wire,auth:{issuer:"https://issuer.example",audience:"aip-api",jwks:{kind:"file",path:join(idp,"jwks.json")}}};
  writeFileSync(config,JSON.stringify(settings));
  const introspected=aip("introspect","--config",config,"--source-schema",source,"--out",join(here,"draft.aip"),"--mapping-out",mapping);assert.equal(introspected.ok,true);
  assert.match(readFileSync(join(here,"draft.aip"),"utf8"),/title: Text/u);
  writeFileSync(config,JSON.stringify({...settings,external_mapping:mapping}));
  const plan=aip("adopt-external",app,"--config",config);assert.deepEqual(plan.businessDDL,[]);
  deploymentAttempted=true;assert.equal(aip("adopt-external",app,"--config",config,"--apply",plan.digest).ok,true);
  assert.equal(aip("provision","--config",config).ok,true);assert.equal(aip("principal","--config",config,"bind","--subject","maker","--actor","1").ok,true);
  const fingerprint=aip("gen",app,"--wire",wire,"--out",join(here,"binding.ts"),"--sdk-import",join(root,"product/sdk/index.ts")).fingerprint;
  server=spawn(bin,["service","serve",app,"--config",config],{cwd:here,env:{...process.env,...env},stdio:["ignore","pipe","pipe"]});
  let stderr="";server.stderr.on("data",c=>stderr+=c);lines=createInterface({input:server.stdout});
  const event=await Promise.race([once(lines,"line").then(([l])=>JSON.parse(l)),once(server,"exit").then(()=>{throw Error(stderr)}),new Promise((_,reject)=>setTimeout(()=>reject(Error("startup "+stderr)),20000).unref())]);
  assert.equal(event.event,"listening");assert.equal(event.fingerprint,fingerprint);
  const base="http://"+event.address;assert.equal(aip("gen",app,"--lang","python","--wire",wire,"--out",join(here,"binding.py")).fingerprint,fingerprint);
  const f={dir:here,base,tokens:{user:token}},client=await tsClient(f);
  const created=await client.bundle({atomic:[{create:"Label",values:{title:"x"}}]},{key:"label-x"});assert.equal(created.ok,true,JSON.stringify(created));
  const pyCreated=pythonRun(f,`
for title,key in [("x ","label-space"),("雪🧊","label-unicode")]:
 r=binding.create_label(client,{"title":title},key=key)
 assert r["ok"],r
print(json.dumps({"ok":True}))
`);assert.equal(pyCreated.ok,true);
  const copied=await client.apply({apply:"Draft.revise",target:{ids:[wire==="safe"?1:"1"]}},{key:"copy-x-space"});
  assert.equal(copied.ok,true,JSON.stringify(copied));
  const physicalRows=JSON.parse(sql(`SELECT json_agg(json_build_object('id',id::text,'trimmed',title::text,'charLength',char_length(title),'octets',octet_length(title),'json',to_json(title)) ORDER BY id) FROM ${source}.label`));
  const q={read:"Label",select:["id","title"],sort:[{field:"id"}]};
  const canon=rows=>rows.map(r=>({...r,id:String(r.id)}));
  const raw=await fetch(base+"/read",{method:"POST",headers:{"content-type":"application/json",authorization:"Bearer "+token,"x-aip-contract":fingerprint},body:JSON.stringify({query:q})}).then(r=>r.json());assert.equal(raw.ok,true);
  const rows=canon((await client.read(q)).rows);assert.deepEqual(rows,canon(raw.rows));
  const py=pythonRun(f,`
q=json.loads(os.environ["QUERY"])
rows=binding.read_label(client,q)
def find(value): return [str(r["id"]) for r in binding.read_label(client,{**q,"filter":[{"field":"title","op":"eq","value":value}]})]
print(json.dumps({"rows":[{"id":str(r["id"]),"title":r["title"]} for r in rows],"eq":{value:find(value) for value in ["x","x ","x  ","雪🧊","雪🧊 "]}}))
`,{env:{QUERY:JSON.stringify(q)}});
  assert.deepEqual(py.rows,rows);
  assert.deepEqual(rows.map(r=>r.id),physicalRows.map(r=>r.id));
  assert.equal(rows[0].title,rows[1].title);
  const matches={};
  for(const value of ["x","x ","x  ","雪🧊","雪🧊 "]){
   matches[value]=canon((await client.read({...q,filter:[{field:"title",op:"eq",value}]})).rows).map(r=>r.id);
   assert.deepEqual(py.eq[value],matches[value]);
  }
  assert.equal(physicalRows[0].trimmed,"x");assert.equal(physicalRows[1].trimmed,"x");
  assert.deepEqual(physicalRows[0].json,physicalRows[1].json);
  assert.equal(physicalRows.find(r=>r.id==="100").trimmed,"x");
  assert.equal(sql(`SELECT count(*) FROM ${schema}.aip_idem`),"4");assert.deepEqual(structure(),initial);
  console.log(JSON.stringify({wire,physicalRows,rows,matching:matches,originalInputs:["x","x ","雪🧊","x "],existingAdoption:true}));
 }finally{
  if(server&&server.exitCode===null&&server.signalCode===null){const ended=once(server,"exit");server.kill("SIGTERM");await ended;}
  lines?.close();
  try{if(deploymentAttempted)sql(`DROP SCHEMA IF EXISTS ${schema} CASCADE; DROP SCHEMA IF EXISTS ${infra} CASCADE;`);}
  finally{try{if(createdSource)sql(`DROP SCHEMA ${source} CASCADE;`);}finally{rmSync(here,{recursive:true,force:true});}}
 }
});
