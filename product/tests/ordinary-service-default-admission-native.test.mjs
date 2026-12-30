// DEFAULT-01/03, HTTP-03: actual typed preflight and local fixture admission.
// Test-owned schemas, short bounded request sequences, no custom middleware.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { after, test } from "node:test";
import { binary, cleanupTemp, run, startFixture } from "../test-support/service-fixture.mjs";
import { pythonRun, sdkEntry, tsClient } from "./final-support.mjs";
import { connect } from "../sdk/index.ts";

const definition=`
resource Visitor { fields { id: Id } rows read when true }
actor Visitor
resource VisitRecord {
  fields { id: Id; owner: Visitor; total: Int(0..20); annotated: Bool }
  rows read when owner = actor
  transition record { from true; allow owner = actor; to total = total + 1 }
  transition annotate { from true; allow owner = actor; to annotated = true }
  expose apply record { target id; bulk maxRows 2 }
  expose apply annotate { target id; bulk maxRows 2 }
  expose read { select id,total,annotated; sort id; budget { rows 10; depth 1; deadline 2s; cost 1000 } }
}
`;
const seed="INSERT INTO ${S}.visitor(id) VALUES (1),(2); INSERT INTO ${S}.visit_record(id,owner_id,total,annotated) VALUES (101,1,0,false),(201,2,0,false);";
const query={read:"VisitRecord",select:["id","total","annotated"],sort:[{field:"id"}]};
const infra=f=>"aip_infra_"+createHash("sha256").update(f.schema).digest("hex").slice(0,52);
const common={definition,seed,actors:{reader:1,other:2},sdkImport:sdkEntry};
const preflight=(f,config=f.configPath)=>JSON.parse(run(binary,["service","preflight",f.appPath,"--config",config]));
const namespaceExists=(f,name)=>f.sql(`SELECT to_regnamespace('${name}') IS NOT NULL`)==="t";
const rateTableExists=f=>f.sql(`SELECT to_regclass('${infra(f)}.aip_rate_limits') IS NOT NULL`)==="t";
const counterRows=f=>rateTableExists(f)?JSON.parse(f.sql(`SELECT COALESCE(json_agg(json_build_array(used,bucket_ms) ORDER BY used,bucket_ms),'[]') FROM ${infra(f)}.aip_rate_limits`)):[];
const read=async(f,token="reader")=>f.post("/read",{query},{token});
const cleanup=async(f)=>{
  await f.stop();
  const appLeft=namespaceExists(f,f.schema),infraLeft=namespaceExists(f,infra(f));
  // Baseline test cleanup is deliberately restricted to this exact fixture
  // so a failed assertion cannot itself leave test data behind.
  if(infraLeft)f.sql(`DROP SCHEMA ${infra(f)} CASCADE`);
  assert.equal(appLeft,false,"own app schema removed");
  assert.equal(infraLeft,false,"own derived infrastructure schema removed");
};
const field=(value,source)=>({value,source});
function effective(f,expected){
  const report=preflight(f);
  assert.equal(report.schema,"aip-preflight/1");
  assert.equal(report.target.configChecked,true);
  const e=report.effectiveConfig;
  assert.equal(e.schema,"aip-effective-config/1");
  assert.equal(e.defaultsContract.status,"compatible");
  for(const [key,value]of Object.entries(expected))assert.deepEqual(e.fields["rate_limit."+key],value);
  assert.equal(JSON.stringify(e).includes(f.dir),false,"effective config must not contain fixture paths");
  return e;
}
after(cleanupTemp);

test("actual service default, empty and window-only profile provenance and cleanup",{timeout:120000},async()=>{
  const fixtures=[];
  try{
    for(const [config,expected,bucket]of [
      [{},{enabled:field(true,"default"),limit:field(600,"default"),window_ms:field(60000,"default")},6000],
      [{rate_limit:{}},{enabled:field(true,"explicit"),limit:field(600,"default"),window_ms:field(60000,"default")},6000],
      [{rate_limit:{window_ms:1000}},{enabled:field(true,"explicit"),limit:field(600,"default"),window_ms:field(1000,"explicit")},100],
      [{rate_limit:null},{enabled:field(false,"explicit-null"),limit:undefined,window_ms:undefined},null],
    ]){
      const f=await startFixture({...common,config});fixtures.push(f);
      effective(f,expected);
      const response=await read(f);assert.equal(response.body.ok,true,JSON.stringify(response.body));
      if(bucket===null){
        assert.deepEqual(counterRows(f),[]);
      }else{
        assert.equal(rateTableExists(f),true);
        assert.deepEqual(counterRows(f),[[1,bucket]],"actual rate store uses the effective configured window");
      }
    }
    // Stop one owned deployment while a separately owned fixture stays live.
    const first=fixtures[0];
    const ownedExtra=await first.addInstance();
    await cleanup(first);
    fixtures.shift();
    // closeFixture also terminates an extra instance when a test exits
    // before an explicit extra.stop() call.
    await assert.rejects(fetch(ownedExtra.base+"/capabilities",{signal:AbortSignal.timeout(1000)}));
    await ownedExtra.stop();
    const sentinel=fixtures[0];
    await assert.rejects(startFixture({...common,config:{schema:sentinel.schema}}),/fixture schema is owned by the fixture/u);
    assert.equal(namespaceExists(sentinel,sentinel.schema),true);
    assert.equal(namespaceExists(sentinel,infra(sentinel)),true);
    assert.equal((await read(sentinel)).body.ok,true);
  }finally{
    const errors=[];
    for(const f of fixtures)try{await cleanup(f)}catch(error){errors.push(error)}
    if(errors.length)throw new AggregateError(errors);
  }
});

for(const wire of ["decimal","safe"]) test(`actual partial policy rate admission and SDK refusal (${wire})`,{timeout:120000},async()=>{
  const f=await startFixture({...common,wire,config:{rate_limit:{limit:2}}});
  let extra;
  try{
    effective(f,{enabled:field(true,"explicit"),limit:field(2,"explicit"),window_ms:field(60000,"default")});
    const config=JSON.parse(readFileSync(f.configPath,"utf8"));
    // Invalid field-level null and duplicate typed field must remain refused in
    // actual CLI; no alternative config is started.
    for(const [name,raw]of [
      ["null-member",JSON.stringify({...config,rate_limit:{limit:null}})],
      ["duplicate-member",JSON.stringify({...config,rate_limit:{limit:2}}).replace('"limit":2','"limit":2,"limit":3')],
    ]){
      const path=join(f.dir,name+".json");writeFileSync(path,raw);
      const result=run(binary,["service","preflight",f.appPath,"--config",path],{allowFail:true});
      assert.notEqual(result.status,0);
      const refusal=JSON.parse(result.stdout);
      assert.equal(refusal.target.configChecked,false);
      assert.equal(refusal.effectiveConfig,undefined);
    }
    const id=n=>wire==="safe"?n:String(n);
    const {contract}=await import(join(f.dir,"binding.ts"));
    extra=await f.addInstance();
    const first=await read(f);
    assert.equal(first.body.ok,true);
    assert.deepEqual(first.body.rows,[{id:id(101),total:0,annotated:false}]);
    const second=await fetch(extra.base+"/read",{method:"POST",headers:{authorization:"Bearer "+f.tokens.reader,"content-type":"application/json","x-aip-contract":f.fingerprint},body:JSON.stringify({query})});
    assert.equal((await second.json()).ok,true);
    const limited=await read(f);
    assert.equal(limited.status,429);
    assert.equal(limited.body.code,"WIRE.RATE_LIMITED");
    assert.equal(limited.body.retry,"later");
    const retry=Number(limited.headers.get("retry-after"));
    assert.ok(Number.isInteger(retry)&&retry>=1&&retry<=60,"documented bounded Retry-After");
    assert.deepEqual(counterRows(f),[[2,6000]],"refusals do not consume additional quota");

    const ts=connect(extra.base,f.tokens.reader,contract);
    await assert.rejects(ts.read(query),error=>error.code==="WIRE.RATE_LIMITED"&&error.retry==="later");
    const py=pythonRun(f,`
from aip_sdk import AipError
q=json.loads(os.environ["QUERY"])
rows=[]
for attempt in range(3):
    try: rows.append({"ok":True,"rows":binding.read_visit_record(client,q)})
    except AipError as error: rows.append({"ok":False,"code":error.code,"retry":error.retry})
print(json.dumps(rows))
`,{token:"other",env:{QUERY:JSON.stringify(query)}});
    assert.deepEqual(py,[
      {ok:true,rows:[{id:id(201),total:0,annotated:false}]},
      {ok:true,rows:[{id:id(201),total:0,annotated:false}]},
      {ok:false,code:"WIRE.RATE_LIMITED",retry:"later"},
    ]);
    // Write route quota is independent of read route quota; actual third
    // write refusal must not change the row or create an idempotency receipt.
    const request={apply:"VisitRecord.record",target:{ids:[id(101)]}};
    for(const key of ["admit-one","admit-two"]){
      const result=await ts.apply(request,{key});
      assert.equal(result.ok,true,JSON.stringify(result));
    }
    const denied=await ts.apply(request,{key:"refused-three"});
    assert.equal(denied.ok,false,JSON.stringify(denied));assert.equal(denied.code,"WIRE.RATE_LIMITED");assert.equal(denied.retry,"later");
    assert.deepEqual(ts.pending(),[]);
    assert.equal(f.sql("SELECT total FROM ${S}.visit_record WHERE id=101"),"2");
    assert.equal(f.sql("SELECT count(*) FROM ${S}.aip_idem"),"2");
    assert.deepEqual(counterRows(f).filter(([used,bucket])=>used===2&&bucket===6000).length,3);
    await extra.stop();extra=null;
    await f.restart();
    assert.equal((await read(f)).status,429,"shared persisted quota is not process-local");
    assert.equal(f.sql("SELECT total FROM ${S}.visit_record WHERE id=101"),"2");
  }finally{try{if(extra)await extra.stop()}finally{await cleanup(f)}}
});

test("native action policy counts declared actions in an ordinary bundle",{timeout:120000},async()=>{
  const f=await startFixture({...common,config:{rate_limit:null,rate_policies:[{name:"ordinary-record",scope:"principal",routes:["write"],actions:["VisitRecord.record"],limit:1,window_ms:60000}]}});
  try{
    const ts=await tsClient(f,"reader");
    const op={apply:"VisitRecord.record",target:{ids:["101"]}};
    const denied=await ts.bundle({atomic:[op,op]},{key:"two-actions"});
    assert.equal(denied.ok,false,JSON.stringify(denied));assert.equal(denied.code,"WIRE.RATE_LIMITED");
    assert.equal(f.sql("SELECT total FROM ${S}.visit_record WHERE id=101"),"0");
    assert.equal(f.sql("SELECT count(*) FROM ${S}.aip_idem"),"0");
    const mixed=await ts.bundle({atomic:[op,{apply:"VisitRecord.annotate",target:{ids:["101"]}}]},{key:"one-action"});
    assert.equal(mixed.ok,true,JSON.stringify(mixed));
    assert.equal((await ts.apply(op,{key:"another-record"})).code,"WIRE.RATE_LIMITED");
    assert.equal((await ts.apply({apply:"VisitRecord.annotate",target:{ids:["101"]}},{key:"unrelated-action"})).ok,true);
    assert.equal(f.sql("SELECT total FROM ${S}.visit_record WHERE id=101"),"1");
    const other=await tsClient(f,"other");
    assert.equal((await other.apply({apply:"VisitRecord.record",target:{ids:["201"]}},{key:"one-action"})).ok,true);
    assert.equal(f.sql("SELECT total FROM ${S}.visit_record WHERE id=201"),"1");
  }finally{await cleanup(f)}
});
