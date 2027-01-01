// Actual cookbook loader and run/check/write orchestration; controlled fixture, no compiler/DB.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import * as tools from "../tools/templates.mjs";

const original = { templates: tools.templatesDir, cookbook: join(tools.root, "product/COOKBOOK.md") };
const step = (name, patch = {}) => ({name, actor:"visitor", post:"/read", body:{query:{read:"Instrument",select:["id"]}}, expect:{ok:true}, ...patch});

function workspace(metaText) {
  const temp = mkdtempSync(join(tmpdir(), "aip-template-admission-"));
  const templates = join(temp, "templates"), dir = join(templates, "instrument");
  mkdirSync(dir, {recursive:true});
  writeFileSync(join(dir, "app.aip"), "actor principal\n");
  writeFileSync(join(dir, "aip.app.json"), "{}");
  writeFileSync(join(dir, "seed.sql"), "-- controlled seed\n");
  writeFileSync(join(dir, "README.md"), "old README");
  writeFileSync(join(templates, "templates.lock.json"), "old lock");
  const cookbook = join(temp, "COOKBOOK.md");
  writeFileSync(cookbook, "old cookbook");
  const path = join(dir, "template.json");
  const metadata = {title:"Instrument inspection",summary:"Independent instrument starter",features:["expose.read"],
                    docs:[],actors:{visitor:1},steps:[step("list instruments")]};
  writeFileSync(path, typeof metaText === "string" ? metaText : JSON.stringify({...metadata,...metaText}));
  tools.relocate({templates,cookbook});
  return {dir,templates,path,cookbook,cleanup(){tools.relocate(original);rmSync(temp,{recursive:true,force:true});}};
}

test("empty or ambiguous cookbook metadata cannot pass a zero-step run or regeneration", async t => {
  for (const [label,meta,pattern] of [
    ["empty steps",{steps:[]},/steps are required/u],
    ["missing steps","{\"title\":\"instrument\"}",/steps are required/u],
    ["duplicate names",{steps:[step("same"),step("same")]},/duplicate step name/u],
    ["duplicate JSON member",'{"title":"instrument","steps":[],"steps":[{}]}',/ambiguous JSON/u],
  ]) await t.test(label,async()=>{
    const w=workspace(meta);
    try {
      let starts=0;
      await assert.rejects(tools.runTemplate("instrument",{async startFixture(){starts++;throw Error("must not start");}}),pattern);
      assert.equal(starts,0);
      const before=[join(w.dir,"README.md"),join(w.templates,"templates.lock.json"),w.cookbook].map(path=>readFileSync(path,"utf8"));
      assert.match(tools.check().join("\n"),pattern);
      assert.throws(()=>tools.write(),pattern);
      assert.deepEqual([join(w.dir,"README.md"),join(w.templates,"templates.lock.json"),w.cookbook].map(path=>readFileSync(path,"utf8")),before);
    } finally {w.cleanup();}
  });
});

test("all-invalid step metadata avoids fixture setup; valid subsequent steps still run in order", async t => {
  const malformed = step("invalid",{post:"/invalid"});
  const good = step("valid");
  for(const [label,steps,wanted] of [["invalid only",[malformed],[false]],["mixed steps",[malformed,good],[false,true]]]) await t.test(label,async()=>{
    const w=workspace({steps});
    let starts=0, posts=0, stops=0;
    try{
      const results=await tools.runTemplate("instrument",{async startFixture(){
        starts++;
        return {async post(){posts++;return {body:{ok:true}};},async stop(){stops++;}};
      }});
      assert.deepEqual(results.map(result=>result.ok),wanted);
      assert.match(results[0].why,/step needs name/u);
      assert.equal(starts,steps.length===1?0:1);
      assert.equal(posts,steps.length===1?0:1);
      assert.equal(stops,starts);
    }finally{w.cleanup();}
  });
});

test("cleanup errors preserve prior cookbook step results and do not report success",async()=>{
  const w=workspace({});
  try {
    const results=await tools.runTemplate("instrument",{async startFixture(){
      return {async post(){return {body:{ok:true}};},async stop(){throw Error("controlled teardown failure");}};
    }});
    assert.deepEqual(results.map(({name,ok})=>[name,ok]),[["list instruments",true],["fixture cleanup",false]]);
    assert.equal(results[1].kind,"cleanup");
    assert.match(results[1].why,/cleanup failed/u);
  }finally{w.cleanup();}
});

test("cookbook CLI refuses invalid arguments before compiler or database work",()=>{
  const cli=join(tools.root,"product/tools/templates.mjs");
  const env=Object.fromEntries(Object.entries(process.env).filter(([k])=>!k.startsWith("PG")&&!k.startsWith("AIP_TEST_DATABASE")&&k!=="AIP_TEST_ADMIN_URL"));
  for(const args of [["list","extra"],["check","extra"],["write","extra"],["run","--unknown"],["run","not-a-template"],["run","private-notes","private-notes"]]){
    const result=spawnSync(process.execPath,[cli,...args],{cwd:tools.root,encoding:"utf8",timeout:10000,env:{...env,AIP_BIN:"/no-compiler-for-test"}});
    assert.ifError(result.error);
    assert.notEqual(result.status,0,args.join(" "));
    assert.match(result.stderr,/usage|unknown template|duplicate template/u,args.join(" "));
    assert.doesNotMatch(result.stderr,/AIP_TEST_DATABASE_URL|no-compiler-for-test/u);
  }
  const listed=spawnSync(process.execPath,[cli,"list"],{cwd:tools.root,encoding:"utf8",timeout:10000,env});
  assert.equal(listed.status,0,listed.stderr);
  assert.deepEqual(listed.stdout.trim().split("\n"),tools.listTemplates());
});

test("actual cookbook CLI starts its fixture lazily, preserves cleanup accounting, and continues later templates",()=>{
  const temp=mkdtempSync(join(tmpdir(),"aip-template-run-cli-"));
  try {
    const product=join(temp,"product"), toolsDir=join(product,"tools"), support=join(product,"test-support");
    const trace=join(temp,"trace.log");
    mkdirSync(toolsDir,{recursive:true}); mkdirSync(support,{recursive:true});
    for(const name of ["templates.mjs","template-contract.mjs","template-lock.mjs","app-manifest.mjs","version.mjs","template-input.mjs"]){
      copyFileSync(join(tools.root,"product/tools",name),join(toolsDir,name));
    }
    writeFileSync(join(support,"service-fixture.mjs"),`
import {appendFileSync} from "node:fs";
const record=x=>appendFileSync(process.env.CONTROLLED_TRACE,x+"\\n");
record("import");
export async function startFixture({definition}){
  const name=definition.trim();
  record("start:"+name);
  if(name==="startup-failure") throw Error("controlled setup failure");
  return {async post(){record("post:"+name);return {body:{ok:true}};},async stop(){record("stop:"+name);if(name==="cleanup-failure")throw Error("controlled cleanup failure");}};
}
export function cleanupTemp(){record("cleanupTemp");}
`);
    for(const [name,steps] of [
      ["empty",[]],
      ["invalid",[step("invalid",{body:undefined})]],
      ["startup-failure",[step("valid")]],
      ["cleanup-failure",[step("valid")]],
      ["later",[step("later")]],
    ]){
      const dir=join(product,"templates",name);
      mkdirSync(dir,{recursive:true});
      writeFileSync(join(dir,"app.aip"),name+"\n");writeFileSync(join(dir,"aip.app.json"),"{}");writeFileSync(join(dir,"seed.sql"),"");
      writeFileSync(join(dir,"template.json"),JSON.stringify({actors:{visitor:1},steps}));
    }
    const invoke=(...names)=>spawnSync(process.execPath,[join(toolsDir,"templates.mjs"),"run",...names],{cwd:temp,encoding:"utf8",timeout:10000,env:{...process.env,CONTROLLED_TRACE:trace}});
    const invalid=invoke("empty","invalid");
    assert.ifError(invalid.error);
    assert.equal(invalid.status,1,invalid.stderr);
    assert.match(invalid.stdout,/empty: template setup failed/u);
    assert.match(invalid.stdout,/invalid: 0\/1 steps passed/u);
    assert.equal(existsSync(trace),false,"no fixture module import for metadata-only failures");
    const run=invoke("startup-failure","cleanup-failure","later");
    assert.equal(run.status,1,run.stderr);
    assert.match(run.stdout,/startup-failure: template setup failed/u);
    assert.match(run.stdout,/cleanup-failure: 1\/1 steps passed; cleanup failed/u);
    assert.match(run.stdout,/later: 1\/1 steps passed/u);
    assert.deepEqual(readFileSync(trace,"utf8").trim().split("\n"),
      ["import","start:startup-failure","start:cleanup-failure","post:cleanup-failure","stop:cleanup-failure","start:later","post:later","stop:later","cleanupTemp"]);
  } finally { rmSync(temp,{recursive:true,force:true}); }
});

test("all committed cookbook inputs retain their exact locked bytes and registered step denominator",()=>{
  tools.relocate(original);
  const lock=JSON.parse(readFileSync(join(original.templates,"templates.lock.json"),"utf8"));
  const names=tools.listTemplates();
  assert.deepEqual(names,Object.keys(lock.templates));
  const hash=text=>createHash("sha256").update(text).digest("hex");
  let total=0;
  for(const name of names){
    const template=tools.loadTemplate(name), entry=lock.templates[name];
    assert.equal(tools.inputsHash(template),entry.inputsSha256,name);
    assert.equal(hash(template.files["app.aip"]),entry.definitionSha256,name);
    assert.equal(template.meta.steps.length,entry.stepCount,name);
    total+=entry.stepCount;
  }
  assert.equal(total,28);
});

test("invalid source encoding is rejected before check, run or regeneration", async()=>{
  for(const file of ["app.aip","aip.app.json","seed.sql","worker.mjs"]){
    const w=workspace(file==="worker.mjs"?{extensions:{"worker.mjs":"worker.mjs"}}:{});
    try {
      writeFileSync(join(w.dir,file),Buffer.from([0xff]));
      assert.match(tools.check().join("\n"),/not valid UTF-8/u);
      assert.throws(()=>tools.write(),/not valid UTF-8/u);
      await assert.rejects(tools.runTemplate("instrument",()=>assert.fail("fixture should not start")),/not valid UTF-8/u);
      assert.equal(readFileSync(w.cookbook,"utf8"),"old cookbook");
    } finally {w.cleanup();}
  }
});

test("readme renders when optional docs are absent",()=>{
  const w=workspace({docs:undefined});
  try {
    const template=tools.loadTemplate("instrument");
    const registry=new Map([["expose.read",{title:"Read",adapters:["postgres"]}]]);
    assert.match(tools.renderReadme(template,registry),/Instrument inspection/u);
  } finally {w.cleanup();}
});
