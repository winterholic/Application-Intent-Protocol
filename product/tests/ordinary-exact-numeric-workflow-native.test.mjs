// Existing exact arithmetic across ordinary managed and adopted PostgreSQL.
// No custom application computation or extension.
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
resource Operator { fields { id: Id } }
actor Operator
resource Mixer {
 fields { id: Id; amount: Decimal(6,2); bias: Decimal(6,2); units: Int(0..100) }
 rows read when true
 check nonNegative when amount >= "0.00"
 transition scale { input { factor: Int(1..5) }; from true; allow true; to amount = amount * input.factor, units = units * input.factor }
 transition divide { input { divisor: Int(1..5) }; from true; allow true; to amount = amount / input.divisor, units = units / input.divisor }
 transition adjust { input { add: Decimal(6,2); subtract: Decimal(6,2) }; from true; allow true; to amount = amount + input.add - input.subtract + this.bias }
 transition rebalance { input { add: Decimal(6,2); subtract: Decimal(6,2) }; from true; allow true; to amount = amount + input.add - input.subtract }
 transition transfer { input { qty: Decimal(6,2) }; from amount >= input.qty; allow true; to amount = amount - input.qty; update Reservoir where mixer = this.id { stored = stored + input.qty }; create TransferReceipt { mixer = this.id; quantity = input.qty } }
 expose apply scale { target id; bulk maxRows 3 }
 expose apply divide { target id; bulk maxRows 3 }
 expose apply adjust { target id; bulk maxRows 3 }
 expose apply rebalance { target id; bulk maxRows 3 }
 expose apply transfer { target id; bulk maxRows 1 }
 expose read { select id,amount,bias,units; sort id; budget { rows 12; depth 1; deadline 2s; cost 1000 } }
}
resource Reservoir {
 fields { id: Id; mixer: Mixer; stored: Decimal(6,2) }
 rows read when true
 unique mixer
 expose read { select id,mixer,stored; sort id; budget { rows 12; depth 1; deadline 2s; cost 1000 } }
}
resource TransferReceipt {
 fields { id: Id; mixer: Mixer; quantity: Decimal(6,2) }
 rows read when true
 expose read { select id,mixer,quantity; sort id; budget { rows 12; depth 1; deadline 2s; cost 1000 } }
}
`;
const seed="INSERT INTO ${S}.operator(id) VALUES(1); INSERT INTO ${S}.mixer(id,amount,bias,units) VALUES (1,12.00,1.25,5),(2,0.01,0.01,7),(3,9999.99,0.01,1),(4,20.00,0.25,60); INSERT INTO ${S}.reservoir(id,mixer_id,stored) VALUES(1,1,4.50);";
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
  psql("BEGIN; CREATE SCHEMA "+src+"; CREATE TABLE "+src+".operator(id bigint PRIMARY KEY); CREATE TABLE "+src+".mixer(id bigint PRIMARY KEY,amount numeric(6,2) NOT NULL,bias numeric(6,2) NOT NULL,units bigint NOT NULL); CREATE TABLE "+src+".reservoir(id bigint PRIMARY KEY,mixer_id bigint NOT NULL UNIQUE REFERENCES "+src+".mixer(id),stored numeric(6,2) NOT NULL); CREATE TABLE "+src+".transfer_receipt(id bigserial PRIMARY KEY,mixer_id bigint NOT NULL REFERENCES "+src+".mixer(id),quantity numeric(6,2) NOT NULL); "+seed.replaceAll("${S}",src)+" COMMIT;");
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
  assert.equal(aip("principal","--config",config,"bind","--subject","operator","--actor","1").ok,true);
  assert.deepEqual(structure(),baseline);
  primary=await launch(f.appPath,config,f.fingerprint);
  return {src,schema,infra,base:primary.base,dir:f.dir,tokens:f.tokens,structureUnchanged:()=>assert.deepEqual(structure(),baseline),
   restart:async()=>{await primary.stop();primary=await launch(f.appPath,config,f.fingerprint);return primary.base;},cleanup};
 }catch(e){await cleanup();throw e;}
}
for(const wire of ["decimal","safe"])for(const profile of ["managed","adopted"])test("ordinary exact numeric workflow "+profile+" ("+wire+")",{timeout:120000},async()=>{
 const f=await startFixture({definition,seed,wire,actors:{operator:1},sdkImport:sdkEntry,serve:profile==="managed"});
 let env,restart,cleanup=async()=>{};
 try{
  if(profile==="adopted"){
   env=await adopt(f);restart=env.restart;cleanup=env.cleanup;
  }else{
   env={src:f.schema,schema:f.schema,infra:infraName(f.schema),base:f.base,dir:f.dir,tokens:f.tokens,structureUnchanged:()=>{}};
   restart=async()=>{await f.restart();return f.base;};
  }
  const id=n=>wire==="safe"?n:String(n),ids=ns=>ns.map(id),{src,schema,infra}=env;
  const sql=()=>JSON.parse(psql("SELECT json_build_object('mixers',(SELECT json_agg(json_build_array(id,amount::text,bias::text,units) ORDER BY id) FROM "+src+".mixer),'reservoir',(SELECT stored::text FROM "+src+".reservoir WHERE id=1),'receipts',(SELECT COALESCE(json_agg(json_build_array(id::text,mixer_id,quantity::text) ORDER BY id),'[]'::json) FROM "+src+".transfer_receipt),'journal',(SELECT COALESCE(json_agg(key ORDER BY key),'[]'::json) FROM "+schema+".aip_idem),'audits',(SELECT count(*) FROM "+infra+".aip_audit))"));
  const initial=sql(),client=await tsClient(env,"operator");
  const step=(action,ns,input)=>({apply:"Mixer."+action,target:{ids:ids(ns)},input});
  const apply=(action,ns,input,key)=>client.apply(step(action,ns,input),{key});
  const refusal=async(p,key,before,code="WIRE.BAD_VALUE")=>{
   const r=await p;assert.equal(r.ok,false,JSON.stringify(r));assert.equal(r.code,code,JSON.stringify(r));assert.deepEqual(sql(),before);
   assert.equal(psql("SELECT count(*) FROM "+schema+".aip_idem WHERE key='"+key+"'"),"0");
  };
  await refusal(apply("scale",[1,4],{factor:2},"scaled"),"scaled",initial);
  await refusal(apply("divide",[1,2],{divisor:2},"divided"),"divided",initial);
  await refusal(apply("rebalance",[1,3],{add:"0.01",subtract:"0.01"},"rebalance"),"rebalance",initial);
  // Row 3 final value would fit; its first intermediate does not.
  assert.equal((await apply("scale",[1],{factor:2},"scaled")).ok,true);
  assert.deepEqual(sql().mixers[0],[1,"24.00","1.25",10]);
  assert.equal((await apply("divide",[1],{divisor:3},"divided")).ok,true);
  assert.deepEqual(sql().mixers[0],[1,"8.00","1.25",3]);
  const adjusted=await apply("adjust",[1],{add:"1.50",subtract:"0.75"},"chain");
  assert.equal(adjusted.ok,true,JSON.stringify(adjusted));
  assert.deepEqual(sql().mixers[0],[1,"10.00","1.25",3]);
  const transferred=await apply("transfer",[1],{qty:"2.50"},"transfer");
  assert.equal(transferred.ok,true,JSON.stringify(transferred));
  let after=sql();assert.deepEqual(after.mixers[0],[1,"7.50","1.25",3]);assert.equal(after.reservoir,"7.00");
  assert.deepEqual(after.receipts.map(r=>r.slice(1)),[[1,"2.50"]]);
  const bad={atomic:[step("transfer",[1],{qty:"0.10"}),step("divide",[1],{divisor:3})]};
  await refusal(client.bundle(bad,{key:"transfer-divide"}),"transfer-divide",after);
  const good={atomic:[step("transfer",[1],{qty:"0.30"}),step("divide",[1],{divisor:3})]};
  const compound=await client.bundle(good,{key:"transfer-divide"});
  assert.equal(compound.ok,true,JSON.stringify(compound));
  const final=sql();
  assert.deepEqual(final.mixers,[[1,"2.40","1.25",1],...initial.mixers.slice(1)]);
  assert.equal(final.reservoir,"7.30");assert.deepEqual(final.receipts.map(r=>r.slice(1)),[[1,"2.50"],[1,"0.30"]]);
  assert.deepEqual(final.journal,["chain","divided","scaled","transfer","transfer-divide"]);
  env.structureUnchanged();
  env.base=await restart();
  const py=pythonRun(env,`
request=json.loads(os.environ["REQUEST"])
result=client.bundle(request["atomic"],key="transfer-divide")
mixers=binding.read_mixer(client,{"read":"Mixer","select":["id","amount","bias","units"],"sort":[{"field":"id"}]})
reservoir=binding.read_reservoir(client,{"read":"Reservoir","select":["id","mixer","stored"]})
receipts=binding.read_transfer_receipt(client,{"read":"TransferReceipt","select":["id","mixer","quantity"],"sort":[{"field":"id"}]})
print(json.dumps({"result":result,"mixers":mixers,"reservoir":reservoir,"receipts":receipts}))
`,{token:"operator",env:{REQUEST:JSON.stringify(good)}});
  assert.equal(py.result.ok,true);assert.equal(py.result.replayed,true);assert.deepEqual(py.result.applied,compound.applied);
  assert.deepEqual(py.mixers.map(r=>[Number(r.id),r.amount,r.bias,r.units]),final.mixers);
  assert.equal(py.reservoir[0].stored,final.reservoir);
  assert.deepEqual(py.receipts.map(r=>[String(r.id),Number(r.mixer),r.quantity]),final.receipts);assert.deepEqual(sql(),final);
  env.structureUnchanged();
  console.log(JSON.stringify({wire,profile,fingerprint:f.fingerprint,final,replayed:py.result.replayed}));
 }finally{try{await cleanup();}finally{await f.stop();}}
});
