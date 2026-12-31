// Actual committed-clone walkthrough and shell behavior. Controlled executables record commands only; no AIP compiler or DB.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { test } from "node:test";

const root = resolve(import.meta.dirname, "../..");
const walkthrough = join(root,"tools/fresh-checkout-walkthrough.mjs");
const committedTemplates = ["order-compose","order-extension","private-notes","ranked-trades","stock-ledger","visit-counter"];

function createFixture(names, extraReadme) {
  const temp=mkdtempSync(join(tmpdir(),"aip-fresh-shell-test-"));
  const repo=join(temp,"repository"), trace=join(temp,"trace.jsonl");
  const binary=join(temp,"controlled-aip.mjs");
  const products=join(repo,"product");
  mkdirSync(join(products,"tools"),{recursive:true});
  mkdirSync(join(products,"templates"),{recursive:true});
  writeFileSync(join(products,"templates",".keep"),"controlled inventory root\n");
  const manifestTool=`import {appendFileSync,existsSync} from "node:fs";
import assert from "node:assert/strict";
import {basename,join} from "node:path";
const [path,...rest]=process.argv.slice(2);
assert.deepEqual(rest,[]);
assert.ok(existsSync(join(path,"app.aip")));
appendFileSync(process.env.FRESH_TRACE,JSON.stringify({kind:"manifest",name:basename(path)})+"\\n");
console.log("ok  unrelated child output must not be counted");`;
  const templateTool=`import {appendFileSync,realpathSync} from "node:fs";
import assert from "node:assert/strict";
const [command,name,...rest]=process.argv.slice(2);
assert.deepEqual(rest,[]);
if(command==="run"){
  assert.equal(realpathSync(process.env.AIP_BIN),realpathSync(process.env.FRESH_BINARY));
  appendFileSync(process.env.FRESH_TRACE,JSON.stringify({kind:"run",name})+"\\n");
} else {
  assert.equal(command,"check");
  assert.equal(name,undefined);
  appendFileSync(process.env.FRESH_TRACE,JSON.stringify({kind:"final-check"})+"\\n");
  if(process.env.FRESH_FINAL_FAIL==="1"){console.error("controlled final check failure");process.exit(9);}
}`;
  writeFileSync(join(products,"tools","app-manifest.mjs"),manifestTool);
  writeFileSync(join(products,"tools","templates.mjs"),templateTool);
  writeFileSync(binary,`#!/usr/bin/env node
import assert from "node:assert/strict";
import {appendFileSync,existsSync,writeFileSync} from "node:fs";
import {basename,dirname} from "node:path";
const [service,command,app,...rest]=process.argv.slice(2);
assert.equal(service,"service");
assert.ok(existsSync(app));
const name=basename(dirname(app));
if(command==="check"){
  assert.deepEqual(rest,[]);
  appendFileSync(process.env.FRESH_TRACE,JSON.stringify({kind:"check",name})+"\\n");
} else {
  assert.equal(command,"gen");
  assert.equal(rest[0],"--out");
  assert.equal(rest.length,2);
  const out=rest[1];
  appendFileSync(process.env.FRESH_TRACE,JSON.stringify({kind:"gen",name,out})+"\\n");
  if(process.env.FRESH_FAIL===name){
    // Even output resembling the private marker must be ignored.
    if(process.env.AIP_FRESH_RECEIPTS)console.log(basename(process.env.AIP_FRESH_RECEIPTS)+":3");
    console.log("ok  fake command output");
    console.error("controlled gen failure");
    process.exit(9);
  }
  writeFileSync(out,"// controlled binding artifact\\n");
}`);
  chmodSync(binary,0o700);
  for(const name of names){
    const dir=join(products,"templates",name);
    mkdirSync(dir,{recursive:true});
    writeFileSync(join(dir,"app.aip"),"// neutral shell fixture, not compiled\n");
    if(extraReadme?.[name]) writeFileSync(join(dir,"README.md"),extraReadme[name]);
    else copyFileSync(join(root,"product","templates",name,"README.md"),join(dir,"README.md"));
  }
  const gitEnv={...process.env,GIT_CONFIG_NOSYSTEM:"1",GIT_CONFIG_GLOBAL:"/dev/null"};
  function git(...args){
    const result=spawnSync("git",args,{cwd:repo,encoding:"utf8",env:gitEnv,timeout:10_000});
    assert.ifError(result.error);
    assert.equal(result.status,0,result.stderr);
    return result.stdout.trim();
  }
  git("init","--quiet");
  git("add",".");
  git("-c","user.name=Fixture","-c","user.email=fixture@example.test","-c","core.hooksPath=/dev/null","commit","--quiet","-m","controlled committed walkthrough");
  function execute({selected=[],quotedTemp=false,fail,finalFail=false,extraArgs=[]}={}){
    if(existsSync(trace))rmSync(trace);
    const tmp=quotedTemp?join(temp,"space 'literal $text"):join(temp,"simple");
    mkdirSync(tmp,{recursive:true});
    const env={...gitEnv,TMPDIR:tmp,AIP_BIN:binary,FRESH_BINARY:binary,FRESH_TRACE:trace};
    delete env.FRESH_FAIL;
    delete env.FRESH_FINAL_FAIL;
    if(fail)env.FRESH_FAIL=fail;
    if(finalFail)env.FRESH_FINAL_FAIL="1";
    const result=spawnSync(process.execPath,[walkthrough,"--repo",repo,...extraArgs,...selected],{
      cwd:root,encoding:"utf8",timeout:25_000,env,maxBuffer:2<<20,
    });
    assert.ifError(result.error);
    const records=existsSync(trace)?readFileSync(trace,"utf8").trim().split("\n").filter(Boolean).map(line=>JSON.parse(line)):[];
    return {result,records,tmp};
  }
  return {temp,repo,git,execute,cleanup:()=>rmSync(temp,{recursive:true,force:true})};
}

test("all six exact committed README blocks report each real successful command", {skip:process.platform==="win32"},async t=>{
  const f=createFixture(committedTemplates);
  try {
    // The fresh walk must use the commit, not an uncommitted README edit.
    writeFileSync(join(f.repo,"product/templates/order-compose/README.md"),"uncommitted changed README\n");
    for(const quotedTemp of [false,true]){
      await t.test(quotedTemp?"path with spaces and literal shell characters":"existing ordinary simple path",()=>{
        const {result,records,tmp}=f.execute({quotedTemp});
        assert.equal(result.status,0,result.stdout+"\n"+result.stderr);
        const ok=result.stdout.split("\n").filter(line=>line.startsWith("ok  "));
        assert.equal(ok.length,31,result.stdout);
        assert.doesNotMatch(result.stdout,/^FAIL/mu);
        assert.deepEqual(records.map(({kind,name})=>[kind,name]),[
          ...committedTemplates.flatMap(name=>["manifest","check","gen","run"].map(kind=>[kind,name])),
          ["final-check",undefined],
        ]);
        for(const name of committedTemplates){
          assert.equal(ok.filter(line=>line.startsWith(`ok   ${name}:`)).length,5,result.stdout);
          const gen=records.find(r=>r.kind==="gen"&&r.name===name);
          assert.ok(gen.out.startsWith(tmp+"/"),gen.out);
          assert.ok(gen.out.endsWith("/out/"+name+"/binding.ts"),gen.out);
        }
      });
    }
  } finally { f.cleanup(); }
});

test("a normal multi-line shell block retains variables, cwd and both quoted output path styles", {skip:process.platform==="win32"},()=>{
  const readme=[
    "# Controlled multiline shell fixture","", "```sh",
    "message='state across shell lines'",
    "export message",
    'destination="/absolute/new-dir"',
    'mkdir -p "$destination"',
    "cd product/templates/multiline",
    "test -f README.md",
    "printf '%s\\n' \\",
    '  "$message" > \'/absolute/new-dir/binding.ts\'',
    'test "$(cat "/absolute/new-dir/binding.ts")" = "$message"',
    "```","",
  ].join("\n");
  const f=createFixture(["multiline"],{multiline:readme});
  try {
    for(const quotedTemp of [false,true]){
      const {result,records}=f.execute({selected:["multiline"],quotedTemp});
      assert.equal(result.status,0,result.stdout+"\n"+result.stderr);
      assert.deepEqual(result.stdout.split("\n").filter(x=>x.startsWith("ok  ")),[
        "ok   multiline: README shell block","ok   templates check in the clone: ",
      ]);
      assert.deepEqual(records,[{kind:"final-check"}]);
    }
  } finally { f.cleanup(); }
});

test("canonical failure reports only completed steps, never output-looking receipts or later commands", {skip:process.platform==="win32"},()=>{
  const f=createFixture(["order-compose"]);
  try {
    const {result,records}=f.execute({selected:["order-compose"],fail:"order-compose"});
    assert.equal(result.status,1,result.stdout+"\n"+result.stderr);
    const ok=result.stdout.split("\n").filter(line=>line.startsWith("ok  "));
    assert.equal(ok.filter(line=>line.startsWith("ok   order-compose:")).length,3,result.stdout);
    assert.match(result.stdout,/FAIL order-compose: aip service gen/);
    assert.match(result.stdout,/FAIL order-compose: the documented gen command left no binding\.ts/);
    assert.doesNotMatch(result.stdout,/^ok.*service gen/mu);
    assert.doesNotMatch(result.stdout,/^ok.*templates\.mjs run order-compose/mu);
    assert.deepEqual(records.map(({kind})=>kind),["manifest","check","gen","final-check"]);
  } finally { f.cleanup(); }
});

test("a failed general shell block is not credited, and fails when binding is absent", {skip:process.platform==="win32"},()=>{
  const readme=["# Controlled failure","```sh","mkdir -p /absolute/new-dir","false",
                "printf skipped > /absolute/new-dir/binding.ts","```",""].join("\n");
  const f=createFixture(["failed"],{failed:readme});
  try {
    const {result}=f.execute({selected:["failed"]});
    assert.equal(result.status,1,result.stdout+"\n"+result.stderr);
    assert.match(result.stdout,/FAIL failed: README shell block/);
    assert.match(result.stdout,/FAIL failed: the documented gen command left no binding\.ts/);
    assert.doesNotMatch(result.stdout,/^ok.*failed:/mu);
  } finally { f.cleanup(); }
});

test("malformed selection arguments never run documented commands", {skip:process.platform==="win32"}, async t=>{
  const f=createFixture(["order-compose"]);
  try {
    for(const [label,extraArgs,selected] of [
      ["missing ref",["--ref"],[]],
      ["duplicate ref",["--ref","HEAD","--ref","HEAD"],[]],
      ["duplicate repo",["--repo",f.repo],[]],
      ["unknown option",["--unknown"],[]],
      ["duplicate template",[],["order-compose","order-compose"]],
      ["unknown template",[],["unknown","order-compose"]],
    ]) await t.test(label,()=>{
      const {result,records}=f.execute({extraArgs,selected});
      assert.notEqual(result.status,0,result.stdout);
      assert.match(result.stderr,/usage|unknown template|duplicate template/u);
      assert.deepEqual(records,[],"no documented steps should execute on invalid selection");
      assert.doesNotMatch(result.stdout,/^ok/mu);
    });
  } finally { f.cleanup(); }
});

test("an explicitly selected historical commit is the exact committed source", {skip:process.platform==="win32"},()=>{
  const f=createFixture(["order-compose"]);
  try {
    const sha=f.git("rev-parse","HEAD");
    writeFileSync(join(f.repo,"product/templates/order-compose/README.md"),"# later source without commands\n");
    f.git("add","."); f.git("-c","user.name=Fixture","-c","user.email=fixture@example.test","commit","--quiet","-m","new docs");
    const {result,records}=f.execute({extraArgs:["--ref",sha],selected:["order-compose"]});
    assert.equal(result.status,0,result.stdout+result.stderr);
    assert.match(result.stdout,new RegExp(" at "+sha,"u"));
    assert.equal(records.filter(record=>record.kind==="run").length,1);
  } finally{f.cleanup();}
});

test("a fresh checkout with no registered templates cannot pass on only a final check", {skip:process.platform==="win32"},()=>{
  const f=createFixture([]);
  try {
    const {result,records}=f.execute();
    assert.notEqual(result.status,0,result.stdout);
    assert.match(result.stderr,/no templates/u);
    assert.deepEqual(records,[]);
  } finally{f.cleanup();}
});

test("missing README and non-file or empty binding do not suppress later valid templates", {skip:process.platform==="win32"},()=>{
  const block = commands => ["# controlled output validation",String.fromCharCode(96,96,96)+"sh",...commands,String.fromCharCode(96,96,96),""].join("\n");
  const f=createFixture(["a-missing","b-directory","c-empty","order-compose"],{
    "a-missing": "# controlled missing README",
    "b-directory": block(["mkdir -p /absolute/new-dir/binding.ts"]),
    "c-empty": block(["mkdir -p /absolute/new-dir",": > /absolute/new-dir/binding.ts"]),
  });
  try{
    f.git("rm","product/templates/a-missing/README.md");
    f.git("-c","user.name=Fixture","-c","user.email=fixture@example.test","commit","--quiet","-m","remove one README");
    const {result,records}=f.execute();
    assert.equal(result.status,1,result.stdout+result.stderr);
    assert.match(result.stdout,/FAIL a-missing: README is missing or unreadable/u);
    assert.match(result.stdout,/FAIL b-directory: the documented gen command left no nonempty binding\.ts file/u);
    assert.match(result.stdout,/FAIL c-empty: the documented gen command left no nonempty binding\.ts file/u);
    assert.ok(records.some(record=>record.kind==="run"&&record.name==="order-compose"));
    assert.equal(records.at(-1).kind,"final-check");
  } finally {f.cleanup();}
});

test("named non-default branch and tag resolve to their exact commits", {skip:process.platform==="win32"},()=>{
  const f=createFixture(["order-compose"]);
  try{
    const defaultBranch=f.git("branch","--show-current");
    const initial=f.git("rev-parse","HEAD");
    f.git("tag","initial-docs",initial);
    f.git("checkout","--quiet","-b","docs-branch");
    writeFileSync(join(f.repo,"branch-note.txt"),"a separately committed note\n");
    f.git("add",".");f.git("-c","user.name=Fixture","-c","user.email=fixture@example.test","commit","--quiet","-m","branch note");
    const branchSha=f.git("rev-parse","HEAD");
    f.git("checkout","--quiet",defaultBranch);
    for(const [ref,sha] of [["docs-branch",branchSha],["initial-docs",initial]]){
      const {result,records}=f.execute({extraArgs:["--ref",ref],selected:["order-compose"]});
      assert.equal(result.status,0,result.stdout+result.stderr);
      assert.match(result.stdout,new RegExp(" at "+sha,"u"));
      assert.ok(records.some(record=>record.kind==="run"));
    }
  }finally{f.cleanup();}
});

test("the final cookbook check failure cannot be hidden by successful documented commands", {skip:process.platform==="win32"},()=>{
  const f=createFixture(["order-compose"]);
  try{
    const {result,records}=f.execute({selected:["order-compose"],finalFail:true});
    assert.equal(result.status,1,result.stdout+result.stderr);
    assert.match(result.stdout,/FAIL templates check in the clone: controlled final check failure/u);
    assert.equal(result.stdout.split("\n").filter(line=>line.startsWith("ok   order-compose:")).length,5);
    assert.doesNotMatch(result.stdout,/^ok.*templates check in the clone/mu);
    assert.equal(records.at(-1).kind,"final-check");
  }finally{f.cleanup();}
});
