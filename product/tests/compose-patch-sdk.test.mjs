// Normal generated compose client support for the newly explicit patch-only
// step descriptor. The compiler/runtime feature is in the paired engine
// package; this exercises the public SDK without a service/provider.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { test } from "node:test";
import { source as legacySource } from "./fixtures/compose-authoring-source.mjs";

const root=resolve(import.meta.dirname,"../..");
const binary=resolve(process.env.AIP_BIN || resolve(root,process.env.CARGO_TARGET_DIR || "target","debug/aip"));
const app=join(root,"product/tests/fixtures/ordinary-compose-patch/app.aip");
const tsc=process.env.AIP_TSC || join(root,"product/sdk-toolchain/node_modules/.bin/tsc");
const typeRoots=process.env.AIP_TS_TYPE_ROOTS || join(root,"product/sdk-toolchain/node_modules/@types");
const sdk=process.env.AIP_INSTALLED_TS_SDK || join(root,"product/sdk/index.ts");
const env=Object.fromEntries(["PATH","HOME","TMPDIR","LANG"].filter(key=>process.env[key]!==undefined).map(key=>[key,process.env[key]]));
function invoke(program,args,dir){
  const result=spawnSync(program,args,{cwd:dir,env,encoding:"utf8",timeout:90_000,maxBuffer:8*1024*1024});
  assert.ifError(result.error);assert.equal(result.signal,null);return result;
}
function good(result){assert.equal(result.status,0,result.stdout+"\n"+result.stderr);return result.stdout;}
for(const wire of ["decimal","safe"]){
  test("normal generated compose patch typing and existing dispatch ("+wire+")",()=>{
    const dir=mkdtempSync(join(tmpdir(),"aip-compose-patch-sdk-"));
    try{
      const binding=join(dir,"binding.ts");
      const legacy=join(dir,"legacy.aip");
      writeFileSync(legacy,legacySource);
      const generation=(file,out)=>invoke(binary,["service","gen",file,"--wire",wire,"--lang","ts","--sdk-import",sdk,"--out",out],dir);
      const generated=JSON.parse(good(generation(app,binding)));
      good(generation(legacy,join(dir,"legacy.ts")));
      assert.match(readFileSync(binding,"utf8"),/patchTransitions: \{ "relabel": \{/u);
      assert.doesNotMatch(readFileSync(join(dir,"legacy.ts"),"utf8"),/patchTransitions:/u);
      const id=wire==="decimal"?'"1"':"1";
      const pre=`import { connect } from ${JSON.stringify(sdk)};
import { contract } from "./binding.ts";
import type { Id } from "./binding.ts";
import { contract as legacyContract } from "./legacy.ts";
import type { Id as LegacyId } from "./legacy.ts";
const client=connect("http://aip.invalid",null,contract);
const oldClient=connect("http://aip.invalid",null,legacyContract);
const piece: Id<"Piece">=${id};
const draft: LegacyId<"Draft">=${id};
`;
      const call=step=>`client.compose({compose:"Piece",targets:{ids:[piece]},steps:[${step}]});`;
      const goodCalls=[
        call('{transition:"relabel",values:{label:"Renamed"}}'),
        call('{transition:"relabel",values:{memo:null},on:"targets"}'),
        call('{transition:"relabel",values:{label:"Renamed",memo:"new"}}'),
        call('{transition:"close"}'),
        'client.compose({compose:"Piece",targets:{ids:[piece]},steps:[{transition:"relabel",values:{memo:null}},{transition:"close"}]});',
        'client.bundle(b=>{b.compose({compose:"Piece",targets:{ids:[piece]},steps:[{transition:"relabel",values:{label:"Renamed"}}]});});',
        'oldClient.compose({compose:"Draft",targets:{ids:[draft]},steps:[{transition:"mark"}]});',
      ];
      const badCalls=[
        call('{transition:"relabel"}'),
        call('{transition:"relabel",values:{}}'),
        call('{transition:"relabel",values:{label:null}}'),
        call('{transition:"relabel",values:{label:3}}'),
        call('{transition:"relabel",values:{memo:3}}'),
        call('{transition:"relabel",values:{unknown:"x"}}'),
        call('{transition:"relabel",values:{label:"x",unknown:"x"}}'),
        call('{transition:"relabel",values:{label:"x"},on:"self"}'),
        call('{transition:"close",values:{label:"x"}}'),
        call('{transition:"unknown",values:{label:"x"}}'),
        'client.bundle(b=>{b.compose({compose:"Piece",targets:{ids:[piece]},steps:[{transition:"relabel",values:{}}]});});',
        'oldClient.compose({compose:"Draft",targets:{ids:[draft]},steps:[{transition:"relabel",values:{label:"x"}}]});',
      ];
      writeFileSync(join(dir,"good.ts"),pre+goodCalls.join("\n")+"\n");
      writeFileSync(join(dir,"bad.ts"),pre+badCalls.join("\n")+"\n");
      const args=["--noEmit","--strict","--target","esnext","--module","nodenext","--moduleResolution","nodenext","--allowImportingTsExtensions","--typeRoots",typeRoots,"--types","node"];
      good(invoke(tsc,[...args,"good.ts"],dir));
      const rejected=invoke(tsc,[...args,"bad.ts"],dir);
      assert.notEqual(rejected.status,0);
      const lines=[...new Set([...rejected.stdout.matchAll(/^bad\.ts\((\d+),\d+\): error TS\d+:/gm)].map(m=>Number(m[1])))].sort((a,b)=>a-b);
      assert.deepEqual(lines,badCalls.map((_,i)=>pre.split("\n").length+i),rejected.stdout);

      // A neutral injected local transport observes the exact nested request,
      // including raw values (not item/const wrappers). Existing response
      // cardinality/ID validation and fixed-transition behavior are retained.
      const runtime=`import assert from "node:assert/strict";
import { connect } from ${JSON.stringify(sdk)};
import { contract, contractFingerprint } from "./binding.ts";
import type { Id } from "./binding.ts";
const id: Id<"Piece">=${id};
const actor=${id};
const calls: unknown[]=[];
const fetcher: typeof fetch=async (url,init)=>{
  const path=new URL(String(url)).pathname;
  if(path==="/session") return new Response(JSON.stringify({ok:true,principal:{actorId:actor},remainingMs:60000}));
  assert.equal(path,"/apply");
  const body=JSON.parse(String(init?.body)); calls.push(body);
  return new Response(JSON.stringify({ok:true,contractFingerprint,applied:[{changed:[id],unchanged:[]},{changed:[id],unchanged:[]}],created:[],tags:["Piece"]}));
};
const client=connect("http://aip.invalid","fixture",contract,fetcher);
const request={compose:"Piece",targets:{ids:[id]},steps:[{transition:"relabel",values:{memo:null}},{transition:"close"}]} as const;
const result=await client.compose(request,{key:"local-patch-example",retries:0});
assert.equal(result.ok,true);
assert.deepEqual(calls,[{key:"local-patch-example",request}]);
assert.equal(contractFingerprint,${JSON.stringify(generated.fingerprint)});
`;
      writeFileSync(join(dir,"runtime.ts"),runtime);
      writeFileSync(join(dir,"package.json"),'{"type":"module"}\n');
      good(invoke(process.execPath,["--experimental-strip-types","runtime.ts"],dir));
    }finally{rmSync(dir,{recursive:true,force:true});}
  });
}
