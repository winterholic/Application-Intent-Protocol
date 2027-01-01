import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { spawnSync } from "node:child_process";
import { chmod, link, lstat, mkdir, mkdtemp, readFile, realpath, rename, rm, symlink, truncate, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { pathToFileURL } from "node:url";
import { test } from "node:test";
import { prepareCommand, stageNodeWorker, verifyNodeWorkerStage, verifyPackage } from "../tools/app-deploy.mjs";

const digest=bytes=>createHash("sha256").update(bytes).digest("hex");
const targets={"darwin-arm64":"aarch64-apple-darwin","darwin-x64":"x86_64-apple-darwin","linux-x64":"x86_64-unknown-linux-gnu","linux-arm64":"aarch64-unknown-linux-gnu"};
const toolBytes=await readFile(new URL("../tools/app-deploy.mjs",import.meta.url));
async function fixture(t) {
  const base=await realpath(await mkdtemp(join(tmpdir(),"aip-node-stage-test-")));
  t.after(()=>rm(base,{recursive:true,force:true}));
  const bundle=join(base,"source-bundle"), prepared=join(base,"prepared","node_modules"), out=join(base,"staged");
  const app={name:"stage-fixture",version:"1.0.0",definition:"app.aip",extensions:{directory:"workers",language:"node",entrypoints:["event.mjs"],enable_writes:false},dependencies:{node:{package_json:"package.json",lockfile:"package-lock.json"}}};
  const packageJson={name:"worker-fixture",version:"1.0.0",dependencies:{"@fixture/format":"1.0.0",leaf:"1.0.0"},devDependencies:{"dev-only":"1.0.0"}};
  const lock={name:packageJson.name,version:packageJson.version,lockfileVersion:3,packages:{
    "":{...packageJson},
    "node_modules/@fixture/format":{version:"1.0.0",dependencies:{leaf:"2.0.0"}},
    "node_modules/@fixture/format/node_modules/leaf":{version:"2.0.0"},
    "node_modules/leaf":{version:"1.0.0"},
    "node_modules/dev-only":{version:"1.0.0",dev:true}
  }};
  const inputFiles={
    "aip.app.json":{role:"manifest",value:app},
    "app.aip":{role:"definition",value:"actor principal\noperation read event {input {} output {value:Text} allow true effect none deadline 2s implementation \"event.run\"}"},
    "workers/event.mjs":{role:"extension",value:"import fmt from '@fixture/format'; import leaf from 'leaf'; export function run(){return {value:fmt+'/'+leaf};}"},
    "package.json":{role:"dependency",value:packageJson},
    "package-lock.json":{role:"lockfile",value:lock},
  };
  const bundleFiles={
    "bin/aip":"#!/bin/sh\nprintf '{\"ok\":true}\\n'\n",
    "config.example.json":"{}","sdk/aip-sdk-1.0.0.tgz":"synthetic sdk","bindings.ts":"export {};","tools/app-deploy.mjs":toolBytes,
  };
  const put=async(path,value)=>{await mkdir(dirname(path),{recursive:true});await writeFile(path,typeof value==="string"||Buffer.isBuffer(value)?value:JSON.stringify(value));};
  const seal=async()=>{
    const files=[];
    for(const [path,row] of Object.entries(inputFiles)){
      await put(join(bundle,"app",path),row.value);files.push({role:row.role,path,sha256:digest(await readFile(join(bundle,"app",path)))});
    }
    const contractDigest=digest(JSON.stringify({name:app.name,version:app.version,definition:app.definition,extensions:app.extensions,dependencies:app.dependencies,files}));
    const contract={app,contractDigest,files,packageLayout:{bin:"bin/aip",definition:"app/app.aip",manifest:"app/aip.app.json",extensions:"app/workers",config:"config.example.json",sdk:"sdk/aip-sdk-1.0.0.tgz",bindings:"bindings.ts",deploy:"tools/app-deploy.mjs"}};
    for(const [path,value] of Object.entries(bundleFiles))await put(join(bundle,path),value);
    await chmod(join(bundle,"bin/aip"),0o755);
    await put(join(bundle,"APP_CONTRACT.json"),contract);
    await put(join(bundle,"BUILD.json"),{format:1,features:[],target:targets[process.platform+"-"+process.arch],app:{name:app.name,version:app.version},contract_digest:contractDigest,binary_sha256:digest(await readFile(join(bundle,"bin/aip")))});
    await put(join(bundle,"APP_SHA256SUMS"),files.map(row=>row.sha256+"  app/"+row.path).join("\n")+"\n");
    const all=[...Object.keys(inputFiles).map(path=>"app/"+path),...Object.keys(bundleFiles),"APP_CONTRACT.json","BUILD.json","APP_SHA256SUMS"];
    await put(join(bundle,"SHA256SUMS"),(await Promise.all(all.map(async path=>digest(await readFile(join(bundle,path)))+"  "+path))).join("\n")+"\n");
  };
  await seal();
  const installedPackage=async(path,name,version,value,dependencies)=>{
    await put(join(prepared,path,"package.json"),{name,version,type:"module",exports:"./index.mjs",...(dependencies?{dependencies}:{})});
    await put(join(prepared,path,"index.mjs"),value);
  };
  await installedPackage("@fixture/format","@fixture/format","1.0.0","import leaf from 'leaf'; export default 'format:'+leaf;",{leaf:"2.0.0"});
  await installedPackage("@fixture/format/node_modules/leaf","leaf","2.0.0","export default 'nested-v2';");
  await installedPackage("leaf","leaf","1.0.0","export default 'root-v1';");
  return {base,bundle,prepared,out,app,packageJson,lock,seal,put,installedPackage};
}
const expectCode=(code)=>error=>error.code===code;
async function absent(path){await assert.rejects(lstat(path),{code:"ENOENT"});}
function cli(path,args){
  const result=spawnSync(process.execPath,[path,...args],{encoding:"utf8",timeout:30000,env:{PATH:process.env.PATH??""}});
  assert.ifError(result.error);return {status:result.status,stdout:result.stdout,stderr:result.stderr};
}

test("prepared runtime lock closure installs an immutable bundle plus independently verified sibling modules, then actual synthetic ESM resolves after relocation",async t=>{
  const f=await fixture(t);
  await mkdir(join(f.prepared,".bin"));const sentinel=join(f.base,"do-not-read.txt");await writeFile(sentinel,"outside fixture");
  await symlink(sentinel,join(f.prepared,".bin","ignored-shim"));
  await writeFile(join(f.prepared,".package-lock.json"),'{"synthetic":"npm bookkeeping only"}');
  const initial=await verifyPackage(f.bundle);
  const sourceTool=join(f.bundle,"tools/app-deploy.mjs");
  const staged=cli(sourceTool,["stage-node-worker","--package",f.bundle,"--dependencies",f.prepared,"--out",f.out]);
  assert.equal(staged.status,0,staged.stderr);const receipt=JSON.parse(staged.stdout);
  assert.equal(receipt.packageCount,3);assert.equal(receipt.registryIntegrity,"not-verified-from-prepared-tree");assert.equal(receipt.sandboxExecution,"not-run");
  assert.deepEqual(receipt.workers.read_only_paths,[join(f.out,"node_modules")]);assert.equal(receipt.workers.directory,join(f.out,"bundle/app/workers"));
  assert.deepEqual((await verifyPackage(f.bundle)).sums,initial.sums);
  assert.deepEqual((await verifyPackage(receipt.bundle)).sums,initial.sums);
  await absent(join(f.out,"node_modules/.bin"));await absent(join(f.out,"node_modules/.package-lock.json"));await absent(join(f.out,"node_modules/dev-only"));
  assert.equal(await readFile(sentinel,"utf8"),"outside fixture");
  await rm(f.bundle,{recursive:true});await rm(dirname(f.prepared),{recursive:true});
  const moved=join(f.base,"relocated");await rename(f.out,moved);
  const installed=join(moved,"bundle");const tool=join(installed,"tools/app-deploy.mjs");
  const verified=cli(tool,["verify-node-worker","--package",installed,"--worker-stage",moved]);
  assert.equal(verified.status,0,verified.stderr);
  const result=JSON.parse(verified.stdout);assert.equal(result.receiptSha256,receipt.receiptSha256);assert.deepEqual(result.workers.read_only_paths,[join(moved,"node_modules")]);
  // Actual independent synthetic ESM resolver, NOT a worker invocation or
  // Auto sandbox fallback. No external package/code is executed.
  const extension=pathToFileURL(join(installed,"app/workers/event.mjs")).href;
  const consumer=spawnSync(process.execPath,["--input-type=module","-e",`import {run} from ${JSON.stringify(extension)};console.log(JSON.stringify(run()));`],{cwd:f.base,env:{PATH:process.env.PATH??""},encoding:"utf8",timeout:10000});
  assert.equal(consumer.status,0,consumer.stderr);assert.deepEqual(JSON.parse(consumer.stdout),{value:"format:nested-v2/root-v1"});
  assert.deepEqual((await verifyPackage(installed)).sums,initial.sums);
});

for(const [name,mutate,code] of [
  ["missing selected transitive",async f=>rm(join(f.prepared,"@fixture/format/node_modules/leaf"),{recursive:true}),"NODE_STAGE_TREE_MISMATCH"],
  ["wrong locked version",async f=>f.put(join(f.prepared,"leaf/package.json"),{name:"leaf",version:"9.0.0"}),"NODE_STAGE_PACKAGE_MISMATCH"],
  ["wrong locked name",async f=>f.put(join(f.prepared,"leaf/package.json"),{name:"other",version:"1.0.0"}),"NODE_STAGE_PACKAGE_MISMATCH"],
  ["extra manifest dependency",async f=>f.put(join(f.prepared,"leaf/package.json"),{name:"leaf",version:"1.0.0",dependencies:{unlocked:"1.0.0"}}),"NODE_STAGE_PACKAGE_MISMATCH"],
  ["extraneous package",async f=>f.installedPackage("unrelated","unrelated","1.0.0","export {};"),"NODE_STAGE_TREE_MISMATCH"],
  ["dev-only prepared tree",async f=>f.installedPackage("dev-only","dev-only","1.0.0","export {};"),"NODE_STAGE_TREE_MISMATCH"],
  ["module symlink",async f=>symlink(join(f.prepared,"leaf/index.mjs"),join(f.prepared,"leaf/alias.mjs")),"NODE_STAGE_FILE_TYPE"],
  ["hard-linked file",async f=>link(join(f.prepared,"leaf/index.mjs"),join(f.prepared,"leaf/second.mjs")),"NODE_STAGE_FILE_TYPE"],
  ["secret-shaped filename",async f=>f.put(join(f.prepared,"leaf/.npmrc"),"fixture-only"),"NODE_STAGE_UNSUPPORTED_FILE"],
  ["native binary",async f=>f.put(join(f.prepared,"leaf/native.node"),"fixture-only"),"NODE_STAGE_UNSUPPORTED_FILE"],
  ["incompatible package platform",async f=>f.put(join(f.prepared,"leaf/package.json"),{name:"leaf",version:"1.0.0",os:["!"+process.platform]}),"NODE_STAGE_PLATFORM_UNSUPPORTED"],
  ["bounded oversized file",async f=>{const path=join(f.prepared,"leaf/large");await f.put(path,"");await truncate(path,64*1024*1024+1);},"NODE_STAGE_LIMIT"],
  ["incomplete transitive lock",async f=>{delete f.lock.packages["node_modules/@fixture/format/node_modules/leaf"];await f.seal();},"NODE_STAGE_LOCK_MISMATCH"],
  ["unreachable lock package",async f=>{f.lock.packages["node_modules/orphan"]={version:"1.0.0"};await f.seal();},"NODE_STAGE_LOCK_MISMATCH"],
  ["lock path traversal",async f=>{f.lock.packages["node_modules/../escape"]={version:"1.0.0"};await f.seal();},"NODE_STAGE_LOCK_UNSUPPORTED"],
  ["lock root direct mismatch",async f=>{f.lock.packages[""]={...f.packageJson,dependencies:{leaf:"2.0.0"}};await f.seal();},"NODE_STAGE_LOCK_MISMATCH"],
  ["native ELF magic without extension",async f=>f.put(join(f.prepared,"leaf/payload"),Buffer.from([0x7f,0x45,0x4c,0x46])),"NODE_STAGE_UNSUPPORTED_FILE"],
]){
  test("stage refuses "+name+" before output ownership",async t=>{
    const f=await fixture(t);await mutate(f);
    await assert.rejects(stageNodeWorker(f.bundle,f.prepared,f.out),expectCode(code));await absent(f.out);
    await verifyPackage(f.bundle);
  });
}

test("stage refuses preexisting, aliased and overlapping output without touching caller data",async t=>{
  const f=await fixture(t);await mkdir(f.out);const sentinel=join(f.out,"sentinel");await writeFile(sentinel,"keep");
  await assert.rejects(stageNodeWorker(f.bundle,f.prepared,f.out),expectCode("OUTPUT_EXISTS"));
  const alias=join(f.base,"alias");await symlink(f.out,alias);
  await assert.rejects(stageNodeWorker(f.bundle,f.prepared,alias),expectCode("OUTPUT_EXISTS"));
  await assert.rejects(stageNodeWorker(f.bundle,f.prepared,join(f.prepared,"nested")),expectCode("NODE_STAGE_PATH"));
  assert.equal(await readFile(sentinel,"utf8"),"keep");await absent(join(f.prepared,"nested"));
});

test("staged preflight rejects wrong mount, resolution overrides and tampered bytes before any runtime launch",async t=>{
  const f=await fixture(t);const report=await stageNodeWorker(f.bundle,f.prepared,f.out);
  const configPath=join(f.base,"operator.json"), config={schema:"aip_fixture",database_url_env:"FIXTURE_RUNTIME_DSN",listen:"127.0.0.1:23199",auth:{jwks:{kind:"file",path:"jwks.json"}},workers:{...report.workers}};
  const env={FIXTURE_RUNTIME_DSN:"synthetic-not-a-real-database"};
  const prepare=()=>prepareCommand({root:report.bundle,action:"preflight",config:configPath,workerStage:f.out},env);
  await f.put(configPath,{...config,workers:{...config.workers,read_only_paths:[dirname(report.workers.read_only_paths[0])]}});
  await assert.rejects(prepare(),expectCode("NODE_STAGE_WORKER_CONFIG"));
  await f.put(configPath,{...config,workers:{...config.workers,environment:{NODE_OPTIONS:"--require unexpected"}}});
  await assert.rejects(prepare(),expectCode("NODE_STAGE_WORKER_CONFIG"));
  await f.put(configPath,config);
  const target=join(f.out,"node_modules/leaf/index.mjs");await chmod(target,0o644);await writeFile(target,"export default 'tampered';");
  await assert.rejects(verifyNodeWorkerStage(report.bundle,f.out),expectCode("NODE_STAGE_RECEIPT_MISMATCH"));
  await assert.rejects(prepare(),expectCode("NODE_STAGE_RECEIPT_MISMATCH"));
  await verifyPackage(report.bundle); // dependency tampering never modified immutable package
});

test("new stage verification refuses extra files, forged receipt and mutated bundle independently",async t=>{
  for(const kind of ["extra","receipt","bundle"]){
    const f=await fixture(t);const report=await stageNodeWorker(f.bundle,f.prepared,f.out);
    if(kind==="extra")await f.put(join(f.out,"node_modules/leaf/extra.mjs"),"export {};");
    if(kind==="receipt"){await chmod(report.receipt,0o644);await writeFile(report.receipt,"{}");}
    if(kind==="bundle")await writeFile(join(report.bundle,"app/workers/event.mjs"),"export {};");
    await assert.rejects(verifyNodeWorkerStage(report.bundle,f.out),expectCode(kind==="bundle"?"CHECKSUM_MISMATCH":"NODE_STAGE_RECEIPT_MISMATCH"));
  }
});
