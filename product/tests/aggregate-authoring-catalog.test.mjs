// Actual local product CLI: discover standalone aggregate request contracts
// and form ordinary offline planner requests without inspecting the DSL.
// No server, provider, or database execution.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { test } from "node:test";

const root = resolve(import.meta.dirname, "../..");
const binary = resolve(process.env.AIP_BIN || resolve(root, process.env.CARGO_TARGET_DIR || "target", "debug/aip"));
const env = Object.fromEntries(["PATH","HOME","TMPDIR","LANG"].filter(key=>process.env[key]!==undefined).map(key=>[key,process.env[key]]));
const source = `resource Researcher { fields { id: Id; active: Bool } }
actor Researcher
enum GaugeState { READY, SERVICED }
access activeResearcher(r: Researcher) = r.active = true
resource Site {
  fields { id: Uuid; label: Text }
  rows read when true
  expose read { select id,label; filter label.eq; sort id; budget { rows 20; depth 1; deadline 1s; cost 100 } }
}
resource Gauge {
  fields { id: Id; site: Site; label: Text(1..30); reading: Int(0..50); note: Text?; state: GaugeState; amount: Decimal(8,2) }
  rows read when true
  expose read { select id,label,site,reading,note,state,amount; refIds site; filter id.in,site.eq,label.prefix,label.fullText,note.isNull,reading.gte,state.in,amount.lte; sort id; budget { rows 20; depth 1; deadline 1s; cost 100 } }
}
resource RawReading {
  fields { id: Id; reading: Int }
  rows read when true
}
resource Report {
  fields { id: Id }
  aggregate countByInput: Int {
    input { siteId: Site.Id; gaugeId: Gauge.Id; minimum: Int(1..50); note: Text? }
    source Gauge
    sourceAccess activeResearcher(actor)
    where site.id = input.siteId and reading >= input.minimum
    callerFilter read
    rowOutput none
    release count
  }
  expose aggregate countByInput
  aggregate totalAmount: Decimal(22,2) {
    input { siteId: Site.Id }
    source Gauge
    sourceAccess activeResearcher(actor)
    where true and site.id = input.siteId
    callerFilter read
    rowOutput none
    release sum(amount)
  }
  expose aggregate totalAmount
  aggregate fixedCount: Int {
    source Gauge
    sourceAccess activeResearcher(actor)
    callerFilter none
    rowOutput none
    release count
  }
  expose aggregate fixedCount
  aggregate rawCount: Int {
    source RawReading
    sourceAccess activeResearcher(actor)
    callerFilter read
    rowOutput none
    release count
  }
  expose aggregate rawCount
  aggregate internalCount: Int {
    source Gauge
    sourceAccess activeResearcher(actor)
    callerFilter none
    rowOutput none
    release count
  }
}
`;

function command(args){
  const result=spawnSync(binary,["service",...args],{cwd:root,env,encoding:"utf8",timeout:30000,maxBuffer:4*1024*1024});
  assert.ifError(result.error);
  assert.equal(result.signal,null);
  return result;
}
function run(args,code){
  const result=command(args);
  assert.equal(result.status,code?1:0,result.stderr || result.stdout);
  assert.equal(code?result.stdout:result.stderr,"");
  const report=JSON.parse(code?result.stderr:result.stdout);
  assert.equal(report.ok, !code);
  if(code)assert.equal(report.code,code);
  return report;
}

for(const wire of ["decimal","safe"])test(`discover and plan standalone aggregate requests, ${wire} wire`,()=>{
  const dir=mkdtempSync(join(tmpdir(),"aip-aggregate-request-catalog-"));
  try {
    const app=join(dir,"report.aip"), request=join(dir,"request.json");
    writeFileSync(app,source);
    const old=run(["catalog",app,"--wire",wire]);
    const projected=run(["catalog",app,"--aggregate-requests","--wire",wire]);
    assert.equal(projected.catalogVersion,"aip-aggregate-requests/1");
    assert.equal(projected.scope,"local-definition");
    assert.equal(projected.availabilityScope,"declared-only");
    for(const flag of ["executed","authorizationChecked","deploymentChecked","adapterChecked"]) assert.equal(projected[flag],false);
    assert.equal(projected.executionDigest,old.executionDigest);
    assert.equal(projected.contractFingerprint,old.contractFingerprint);
    assert.equal(projected.idWire,old.idWire);
    assert.equal(old.aggregateRequests,undefined);
    const declarations=projected.aggregateRequests;
    assert.deepEqual(Object.keys(declarations),["Report.countByInput","Report.fixedCount","Report.rawCount","Report.totalAmount"]);
    assert.deepEqual(projected.filterLimits,{maxInValues:50,maxOrGroups:1,maxOrConditions:10,maxConditions:32});
    const typed=declarations["Report.countByInput"];
    assert.equal(typed.inputRequired,true);
    assert.deepEqual(Object.keys(typed.input),["gaugeId","minimum","note","siteId"]);
    assert.equal(typed.input.siteId.identity,"uuid");
    assert.equal(typed.input.siteId.json,"string");
    assert.equal(typed.input.gaugeId.identity,"integer");
    assert.equal(typed.input.gaugeId.json,wire==="decimal"?"string":"integer");
    assert.deepEqual(typed.input.minimum.range,[1,50]);
    assert.equal(typed.input.note.nullable,true);
    assert.equal(typed.output.kind,"Int");
    assert.equal(typed.filter.mode,"read");
    assert.equal(typed.filter.memberAllowed,true);
    assert.equal(typed.filter.orGroupsAllowed,true);
    assert.deepEqual(Object.keys(typed.filter.direct),["amount.lte","id.in","label.prefix","note.isNull","reading.gte","site.eq","state.in"]);
    assert.equal(typed.filter.direct["note.isNull"].value.kind,"Bool");
    assert.equal(typed.filter.direct["id.in"].value.json,"array");
    assert.equal(typed.filter.direct["id.in"].value.element.json,wire==="decimal"?"string":"integer");
    assert.equal(typed.filter.direct["site.eq"].value.identity,"uuid");
    assert.deepEqual(typed.filter.direct["state.in"].value.element.values,["READY","SERVICED"]);
    assert.equal(typed.filter.direct["amount.lte"].value.scale,2);
    assert.equal(typed.filter.direct["label.fullText"],undefined);
    assert.equal(declarations["Report.fixedCount"].inputRequired,false);
    assert.deepEqual(declarations["Report.fixedCount"].filter,{mode:"none",memberAllowed:false,orGroupsAllowed:false,direct:{}});
    assert.deepEqual(declarations["Report.rawCount"].filter,{mode:"read",memberAllowed:false,orGroupsAllowed:false,direct:{}});
    assert.equal(declarations["Report.totalAmount"].output.precision,22);
    assert.equal(declarations["Report.totalAmount"].output.scale,2);
    assert.equal(declarations["Report.totalAmount"].output.json,"string");
    for(const forbidden of ["sourceAccess","activeResearcher","internalCount","where","implementation","rowRead","publicDeclarations","RawReading"]){
      assert.ok(!JSON.stringify(projected).includes(forbidden),forbidden);
    }
    const planArgs=["explain-read",app,"--request",request,"--now","2026-12-31T00:00:00Z","--wire",wire];
    const aggregate="Report.countByInput", input={siteId:"00000000-0000-4000-8000-000000000001",gaugeId:wire==="decimal"?"1":1,minimum:2,note:null};
    const direct=typed.filter.direct;
    const filter=[
      {field:direct["site.eq"].field,op:direct["site.eq"].op,value:input.siteId},
      {field:direct["id.in"].field,op:direct["id.in"].op,value:[input.gaugeId]},
      {or:[{field:"reading",op:"gte",value:5},{field:"note",op:"isNull",value:true}]},
    ];
    writeFileSync(request,JSON.stringify({aggregate,input,filter}));
    const plan=run(planArgs);
    assert.equal(plan.executionDigest,projected.executionDigest);
    assert.equal(plan.outputType.value.ty,"Int");
    assert.equal(plan.executed,false);
    const {note,...missing}=input;
    writeFileSync(request,JSON.stringify({aggregate,input:missing,filter}));
    run(planArgs,"WIRE.BAD_REQUEST");
    writeFileSync(request,JSON.stringify({aggregate,input:{...input,minimum:51}}));
    run(planArgs,"WIRE.BAD_VALUE");
    for(const name of ["Report.fixedCount","Report.rawCount"]){
      writeFileSync(request,JSON.stringify({aggregate:name}));
      assert.equal(run(planArgs).outputType.value.ty,"Int");
      writeFileSync(request,JSON.stringify({aggregate:name,filter:[]}));
      run(planArgs,"WIRE.FILTER_NOT_ALLOWED");
    }
    // A root read's fullText and relation fields do not become
    // aggregate caller-filter entries even though the source exposes them.
    writeFileSync(request,JSON.stringify({aggregate,input,filter:[{field:"label",op:"fullText",value:"gauge"}]}));
    run(planArgs,"WIRE.UNSUPPORTED");
    const related=join(dir,"related.aip");
    writeFileSync(related,source.replace("refIds site; filter id.in","refIds site; traverse site { select id,label } relationFilter site.label.eq; filter id.in")
      .replace("amount.lte; sort id; budget { rows 20; depth 1","amount.lte; sort id; budget { rows 20; depth 2"));
    const relatedView=run(["catalog",related,"--aggregate-requests","--wire",wire]);
    assert.equal(relatedView.aggregateRequests[aggregate].filter.direct["site.label.eq"],undefined);
    const relatedArgs=["explain-read",related,"--request",request,"--now","2026-12-31T00:00:00Z","--wire",wire];
    writeFileSync(request,JSON.stringify({aggregate,input,filter:[{field:"site.label",op:"eq",value:"north"}]}));
    run(relatedArgs,"WIRE.FILTER_NOT_ALLOWED");
    const empty=join(dir,"no-aggregates.aip");
    writeFileSync(empty,"actor principal\nresource Sample { fields { id: Id } rows read when true }\n");
    assert.deepEqual(run(["catalog",empty,"--aggregate-requests","--wire",wire]).aggregateRequests,{});
    for(const mode of ["--public","--canonical"]){
      const existing=run(["catalog",app,mode,"--wire",wire]);
      assert.equal(existing.aggregateRequests,undefined);
      const conflict=command(["catalog",app,"--aggregate-requests",mode,"--wire",wire]);
      assert.equal(conflict.status,2);
      assert.equal(conflict.stdout,"");
    }
  }finally{rmSync(dir,{recursive:true,force:true});}
});
