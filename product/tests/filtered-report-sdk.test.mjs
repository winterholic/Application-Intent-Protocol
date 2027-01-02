// Generated opt-in report filter: existing typed values and ordinary read
// transport; actual database/canonical admission belongs to the paired core.
import assert from "node:assert/strict";
import {spawnSync} from "node:child_process";
import {mkdtempSync,readFileSync,rmSync,writeFileSync} from "node:fs";
import {tmpdir} from "node:os";
import {join,resolve} from "node:path";
import {test} from "node:test";

const root=resolve(import.meta.dirname,"../..");
const binary=resolve(process.env.AIP_BIN || resolve(root,process.env.CARGO_TARGET_DIR || "target","debug/aip"));
const app=join(root,"product/tests/fixtures/ordinary-filtered-report/app.aip");
const tsc=process.env.AIP_TSC || join(root,"product/sdk-toolchain/node_modules/.bin/tsc");
const typeRoots=process.env.AIP_TS_TYPE_ROOTS || join(root,"product/sdk-toolchain/node_modules/@types");
const sdk=process.env.AIP_INSTALLED_TS_SDK || join(root,"product/sdk/index.ts");
const env=Object.fromEntries(["PATH","HOME","TMPDIR","LANG"].filter(k=>process.env[k]!==undefined).map(k=>[k,process.env[k]]));
function invoke(program,args,dir){
  const result=spawnSync(program,args,{cwd:dir,env,encoding:"utf8",timeout:90000,maxBuffer:8*1024*1024});
  assert.ifError(result.error);assert.equal(result.signal,null);return result;
}
function good(result){assert.equal(result.status,0,result.stdout+"\n"+result.stderr);return result.stdout;}
for(const wire of ["decimal","safe"]){
  test("generated report filter narrows typed caller requests without changing ordinary filters or legacy reports ("+wire+")",()=>{
    const dir=mkdtempSync(join(tmpdir(),"aip-filtered-report-sdk-"));
    try{
      const input=readFileSync(app,"utf8");
      const legacyText=input.replace(/^\s*reportFilter[^\r\n]*\r?\n/m,"\n");
      assert.notEqual(legacyText,input);
      const legacy=join(dir,"legacy.aip");
      writeFileSync(legacy,legacyText);
      const gen=(file,output)=>good(invoke(binary,["service","gen",file,"--wire",wire,"--lang","ts","--sdk-import",sdk,"--out",join(dir,output)],dir));
      gen(app,"binding.ts");gen(legacy,"legacy.ts");
      const binding=readFileSync(join(dir,"binding.ts"),"utf8");
      assert.match(binding,/reportFilter:/u);
      assert.doesNotMatch(readFileSync(join(dir,"legacy.ts"),"utf8"),/reportFilter:/u);
      // Actual CLI public projection exposes only declared caller input, not report source or policy.
      const publicCatalog=(program,file)=>good(invoke(program,["service","catalog",file,"--wire",wire,"--public"],dir));
      const currentPublic=JSON.parse(publicCatalog(binary,app));
      const oldRaw=publicCatalog(binary,legacy),legacyPublic=JSON.parse(oldRaw);
      const read=currentPublic.declarations.resources.Metric.read;
      assert.deepEqual(read.report.filter,["amount.isNull","happened.gte","happened.lt","status.eq"]);
      assert.ok(read.filter.includes("cleared.eq"));
      assert.ok(!read.report.filter.includes("cleared.eq"));
      assert.ok(!Object.hasOwn(read.report,"definition"));
      assert.ok(!Object.hasOwn(legacyPublic.declarations.resources.Metric.read.report,"filter"));
      const stripped=structuredClone(currentPublic.declarations);
      delete stripped.resources.Metric.read.report.filter;
      assert.deepEqual(stripped,legacyPublic.declarations);
      const baseline=process.env.AIP_REPORT_FILTER_BASELINE_BIN;
      if(baseline) assert.equal(oldRaw,publicCatalog(resolve(baseline),legacy),"exact old public catalog bytes");
      const pre='import {connect} from '+JSON.stringify(sdk)+';\nimport {contract} from "./binding.ts";\nimport {contract as legacy} from "./legacy.ts";\nconst client=connect("http://aip.invalid",null,contract);\nconst old=connect("http://aip.invalid",null,legacy);\n';
      const positives=[
        'client.report("Metric");',
        'client.report("Metric",{filter:[]});',
        'client.report("Metric",{filter:[{field:"status",op:"eq",value:"ready"},{field:"happened",op:"gte",value:"2026-12-01T00:00:00Z"},{field:"happened",op:"lt",value:"2027-01-01T00:00:00Z"},{field:"amount",op:"isNull",value:false}],order:"sumDesc"});',
        'old.report("Metric",{limit:1});',
        'client.read({read:"Metric",select:["region"],filter:[{field:"cleared",op:"eq",value:true}]});',
        'old.read({read:"Metric",select:["region"],filter:[{field:"cleared",op:"eq",value:true}]});',
      ];
      const negatives=[
        'client.report("Metric",{filter:[{field:"cleared",op:"eq",value:true}]});',
        'client.report("Metric",{filter:[{field:"status",op:"contains",value:"ready"}]});',
        'client.report("Metric",{filter:[{field:"status",op:"eq",value:1}]});',
        'client.report("Metric",{filter:[{field:"happened",op:"gte",value:1}]});',
        'client.report("Metric",{filter:[{field:"amount",op:"isNull",value:"true"}]});',
        'client.report("Metric",{filter:[{and:[]}]});',
        'client.report("Metric",{filterTree:{and:[]}});',
        'old.report("Metric",{filter:[]});',
      ];
      writeFileSync(join(dir,"good.ts"),pre+positives.join("\n")+"\n");
      writeFileSync(join(dir,"bad.ts"),pre+negatives.join("\n")+"\n");
      const args=["--noEmit","--strict","--target","esnext","--module","nodenext","--moduleResolution","nodenext","--allowImportingTsExtensions","--typeRoots",typeRoots,"--types","node"];
      good(invoke(tsc,[...args,"good.ts"],dir));
      const rejected=invoke(tsc,[...args,"bad.ts"],dir);
      assert.notEqual(rejected.status,0);
      const lines=[...new Set([...rejected.stdout.matchAll(/^bad\.ts\((\d+),\d+\): error TS\d+:/gm)].map(m=>Number(m[1])))].sort((a,b)=>a-b);
      assert.deepEqual(lines,negatives.map((_,i)=>pre.split("\n").length+i),rejected.stdout);
      const runtime='import assert from "node:assert/strict";\nimport {connect} from '+JSON.stringify(sdk)+';\nimport {contract,contractFingerprint} from "./binding.ts";\nimport {contract as legacy,contractFingerprint as oldFingerprint} from "./legacy.ts";\n'+
`const calls:unknown[]=[];
const row={group0:"North",group1:"2026-12-01",count:2,sum:"3.00"};
const filters=contract.readDescriptors.Metric.report.definition.filter;
assert.deepEqual([...filters].sort(),["amount.isNull","happened.gte","happened.lt","status.eq"]);
const fetcher=(fingerprint:string):typeof fetch=>async(url,init)=>{
  if(new URL(String(url)).pathname==="/session")return new Response(JSON.stringify({ok:true,principal:{actorId:"1"},remainingMs:60000}));
  assert.equal(new URL(String(url)).pathname,"/read");const query=JSON.parse(String(init?.body)).query;calls.push(query);
  return new Response(JSON.stringify({ok:true,contractFingerprint:fingerprint,deps:[],rows:query.report===true?[row]:[{region:"North"}],maxAgeMs:0}));
};
const client=connect("http://aip.invalid","fixture",contract,fetcher(contractFingerprint));
const old=connect("http://aip.invalid","fixture",legacy,fetcher(oldFingerprint));
const filter=[{field:"status",op:"eq",value:"ready"},{field:"happened",op:"gte",value:"2026-12-01T00:00:00Z"},{field:"happened",op:"lt",value:"2027-01-01T00:00:00Z"},{field:"amount",op:"isNull",value:false}] as const;
assert.deepEqual((await client.report("Metric",{filter,limit:1})).rows,[row]);
assert.deepEqual(calls.pop(),{read:"Metric",report:true,filter,limit:1});
assert.deepEqual((await client.report("Metric",{filter:[]})).rows,[row]);
assert.deepEqual(calls.pop(),{read:"Metric",report:true,filter:[]});
assert.deepEqual((await old.report("Metric")).rows,[row]);
assert.deepEqual(calls.pop(),{read:"Metric",report:true});
const ordinary={read:"Metric",select:["region"],filter:[{field:"cleared",op:"eq",value:true}]} as const;
assert.deepEqual((await client.read(ordinary)).rows,[{region:"North"}]);assert.deepEqual(calls.pop(),ordinary);
assert.deepEqual((await old.read(ordinary)).rows,[{region:"North"}]);assert.deepEqual(calls.pop(),ordinary);
for(const filter of [null,{},[{field:"cleared",op:"eq",value:true}],[{field:"status",op:"contains",value:"x"}],[{field:"status",op:"eq"}],[{field:"status",op:"eq",value:"x",extra:true}],[{and:[]}]]) {
  await assert.rejects((client as any).report("Metric",{filter}),{code:"WIRE.BAD_VALUE"});
}
await assert.rejects((old as any).report("Metric",{filter:[]}),{code:"WIRE.BAD_VALUE"});
await assert.rejects((client as any).report("Metric",{filterTree:{and:[]}}),{code:"WIRE.BAD_VALUE"});
assert.equal(calls.length,0);
assert.deepEqual((await client.report("Metric",{filter:undefined})).rows,[row]);
assert.deepEqual(calls.pop(),{read:"Metric",report:true});
`;
      writeFileSync(join(dir,"runtime.ts"),runtime);
      writeFileSync(join(dir,"package.json"),'{"type":"module"}\n');
      good(invoke(process.execPath,["--experimental-strip-types","runtime.ts"],dir));
    }finally{rmSync(dir,{recursive:true,force:true});}
  });
}
