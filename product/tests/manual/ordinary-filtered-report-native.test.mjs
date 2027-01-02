// Filtered reporting uses declared scalar filters before GROUP BY, retaining
// exact visible-row semantics, decimal sum, UTC buckets, and result bounds.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {createHash} from "node:crypto";
import {readFileSync} from "node:fs";
import {binary,cleanupTemp,run,startFixture} from "../../test-support/service-fixture.mjs";
import {pythonRun,tsClient,sdkEntry} from "../final-support.mjs";
import {adoptedComposeFixture} from "./compose-patch-profile-fixture.mjs";
const definition=readFileSync(new URL("../fixtures/ordinary-filtered-report/app.aip",import.meta.url),"utf8");
const infrastructure=schema=>"aip_infra_"+createHash("sha256").update(schema).digest("hex").slice(0,52);
const sourceDDL="CREATE TABLE ${S}.reporter(id bigint PRIMARY KEY); CREATE TABLE ${S}.metric(id bigint PRIMARY KEY,region text NOT NULL,happened timestamptz NOT NULL,status text NOT NULL,amount numeric(6,2),cleared boolean NOT NULL);";
const seed="INSERT INTO ${S}.reporter(id) VALUES(1); INSERT INTO ${S}.metric(id,region,happened,status,amount,cleared) VALUES "+
 "(1,'north','2026-01-01T00:00:00Z','ready',12.25,true),(2,'north','2026-01-15T12:00:00Z','ready',null,true),(3,'north','2026-01-20T00:00:00Z','draft',100,true),"+
 "(4,'south','2026-02-01T00:00:00+09:00','ready',-3.25,true),(5,'south','2026-02-01T00:00:00Z','ready',8.50,true),(6,'south','2026-01-10T00:00:00Z','ready',99,false),(7,'north','2026-02-12T00:00:00Z','ready',null,true);";
after(cleanupTemp);
for(const profile of ["managed","adopted"])for(const wire of ["decimal","safe"])test("declared direct-filter grouped report with independent SQL oracle ("+profile+", "+wire+")",{timeout:120000},async()=>{
 const spec={definition,seed,wire,actors:{clerk:1},sdkImport:sdkEntry,infrastructure};
 const f=profile==="managed"?await startFixture(spec):await adoptedComposeFixture({...spec,actorTable:"reporter",sourceDDL});
 try {
  const physical=f.physical??f.sql;
  const rows=(where="",order="group0,group1",limit=12,having="")=>JSON.parse(physical("SELECT COALESCE(json_agg(json_build_object('group0',group0,'group1',group1,'count',n,'sum',total)),'[]'::json) FROM (SELECT region group0,date_trunc('month',happened AT TIME ZONE 'UTC')::date group1,count(*) n,coalesce(sum(amount),0)::numeric(38,2)::text total FROM ${S}.metric WHERE cleared "+where+" GROUP BY 1,2 "+having+" ORDER BY "+order+" LIMIT "+limit+") grouped"));
  const client=await tsClient(f,"clerk");
  const local=JSON.parse(run(binary,["service","catalog",f.appPath,"--wire",wire,"--public"]));
  const capabilities=await fetch(f.base+"/capabilities",{method:"POST",headers:{"content-type":"application/json",authorization:"Bearer "+f.tokens.clerk},body:JSON.stringify({projection:"aip-public-declarations/1"})});
  const projected=await capabilities.json();
  assert.equal(projected.ok,true,JSON.stringify(projected));
  assert.equal(projected.contractFingerprint,f.fingerprint);
  assert.deepEqual(projected.declarations,local.declarations);
  assert.deepEqual(projected.declarations.resources.Metric.read.report.filter,["amount.isNull","happened.gte","happened.lt","status.eq"]);
  assert.ok(!Object.hasOwn(projected.declarations.resources.Metric.read.report,"definition"));
  const check=async(options,expected)=>{
   const result=await client.report("Metric",options);
   assert.deepEqual(result.rows,expected);
   const py=pythonRun(f,`
opts=json.loads(os.environ["OPTIONS"])
if "minCount" in opts: opts["min_count"]=opts.pop("minCount")
print(json.dumps(binding.report_metric(client,**opts)))
`,{token:"clerk",env:{OPTIONS:JSON.stringify(options)}});
   assert.deepEqual(py,expected);
  };
  const status={field:"status",op:"eq",value:"ready"},gte={field:"happened",op:"gte",value:"2026-01-01T00:00:00Z"},lt={field:"happened",op:"lt",value:"2026-02-01T00:00:00Z"},nullable={field:"amount",op:"isNull",value:true};
  await check({},rows());
  await check({filter:[]},rows());
  const expected=rows("AND status='ready' AND happened >= '2026-01-01T00:00:00Z' AND happened < '2026-02-01T00:00:00Z'");
  assert.deepEqual(expected,[{group0:"north",group1:"2026-01-01",count:2,sum:"12.25"},{group0:"south",group1:"2026-01-01",count:1,sum:"-3.25"}]);
  await check({filter:[status,gte,lt]},expected);
  await check({filter:[status,nullable]},rows("AND status='ready' AND amount IS NULL"));
  await check({filter:[status,gte,lt],minCount:2,order:"countDesc",limit:1},rows("AND status='ready' AND happened >= '2026-01-01T00:00:00Z' AND happened < '2026-02-01T00:00:00Z'","n DESC,group0,group1",1,"HAVING count(*) >= 2"));
  await check({filter:[{...status,value:"missing"}]},[]);
  const raw=async(query)=>{
   const r=await fetch(f.base+"/read",{method:"POST",headers:{"content-type":"application/json",authorization:"Bearer "+f.tokens.clerk,"x-aip-contract":f.fingerprint},body:JSON.stringify({query:{read:"Metric",report:true,...query}})});
   return r.json();
  };
  for(const [query,code] of [
   [{filter:null},"WIRE.BAD_REQUEST"],[{filter:[{field:"cleared",op:"eq",value:true}]},"WIRE.FILTER_NOT_ALLOWED"],
   [{filter:[{...status,op:"contains"}]},"WIRE.FILTER_NOT_ALLOWED"],[{filter:[status,status]},"WIRE.DUPLICATE"],
   [{filter:[{...gte,value:"not-time"}]},"WIRE.BAD_VALUE"],[{filter:[{...nullable,value:"true"}]},"WIRE.BAD_VALUE"],
   [{filter:[{or:[status,nullable]}]},"WIRE.UNKNOWN_KEY"],[{filter:[status],limit:13},"WIRE.ROWS_EXCEEDED"],
  ]){const r=await raw(query);assert.equal(r.ok,false,JSON.stringify(r));assert.equal(r.code,code,JSON.stringify(r));}
  assert.equal(physical("SELECT count(*) FROM ${S}.metric"),"7");f.verifySource?.();
  console.log(JSON.stringify({wire,profile,expected,nullGroups:rows("AND status='ready' AND amount IS NULL"),unfiltered:rows()}));
 }finally{await f.stop();}
});
