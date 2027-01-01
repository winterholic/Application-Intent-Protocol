// Controlled author-loop process proof: no real compiler, database, service or worker is invoked.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, copyFileSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";

const root = join(import.meta.dirname,"../..");

test("a failed fixture teardown retains the evaluated revision, scenario counts and failed outcome", { skip: process.platform === "win32" }, () => {
  const dir = mkdtempSync(join(tmpdir(),"aip-author-cleanup-"));
  try {
    const loop = join(dir,"tools/author-loop");
    const task = join(loop,"tasks/parcel");
    const support = join(dir,"product/test-support");
    const workspace = join(dir,"workspace");
    const trace = join(dir,"trace.jsonl");
    mkdirSync(join(task,"start"),{recursive:true});
    mkdirSync(support,{recursive:true});
    for (const name of ["eval.mjs","lib.mjs","arguments.mjs","ledger-contract.mjs"]) copyFileSync(join(root,"tools/author-loop",name),join(loop,name));
    writeFileSync(join(task,"TASK.md"),"# Independent parcel authoring orchestration fixture\n");
    const source = "actor principal\n";
    writeFileSync(join(task,"start/app.aip"),source);
    writeFileSync(join(task,"oracle.mjs"),`
export const actors = {};
export const seed = "";
export const scenarios = [
  ["parcel lookup", async fixture => { await fixture.exercise("lookup"); }],
  ["parcel confirmation", async fixture => { await fixture.exercise("confirm"); if (process.env.CONTROLLED_SCENARIO_FAIL==="1") throw Error("controlled scenario failed"); }],
];`);
    writeFileSync(join(support,"service-fixture.mjs"),`
import { appendFileSync } from "node:fs";
const record = value => appendFileSync(process.env.CONTROLLED_TRACE,JSON.stringify(value)+"\\n");
export async function startFixture({definition}) {
  record({action:"start",definition});
  return {
    async exercise(name) { record({action:name}); },
    async stop() {
      record({action:"stop"});
      if(process.env.CONTROLLED_CLEANUP_FAIL === "1") throw Error("synthetic-connection-secret-must-not-be-emitted");
    },
  };
}
export function cleanupTemp() { record({action:"cleanupTemp"}); }
`);
    const compiler = join(dir,"controlled-check.mjs");
    writeFileSync(compiler,`#!/usr/bin/env node
import assert from "node:assert/strict";
import { appendFileSync,readFileSync } from "node:fs";
const [service,check,path,...extra] = process.argv.slice(2);
assert.deepEqual([service,check,...extra],["service","check"]);
appendFileSync(process.env.CONTROLLED_TRACE,JSON.stringify({action:"check",definition:readFileSync(path,"utf8")})+"\\n");
console.log(JSON.stringify({ok:true,executionDigest:"a".repeat(64),advisories:[]}));
`);
    chmodSync(compiler,0o700);
    const env = Object.fromEntries(Object.entries(process.env).filter(([k]) => !k.startsWith("PG") && !k.startsWith("AIP_TEST_DATABASE") && k!=="AIP_TEST_ADMIN_URL"));
    const invoke = (args,extras={}) => spawnSync(process.execPath,[join(loop,"eval.mjs"),...args],{
      cwd:dir,encoding:"utf8",timeout:10_000,env:{...env,AIP_BIN:compiler,CONTROLLED_TRACE:trace,...extras}
    });
    const initialized = invoke(["init","parcel",workspace]);
    assert.ifError(initialized.error);
    assert.equal(initialized.status,0,initialized.stderr);
    const ledger = () => JSON.parse(readFileSync(join(workspace,".author-loop/ledger.json"),"utf8"));
    const readTrace = () => readFileSync(trace,"utf8").trim().split("\n").map(line=>JSON.parse(line));
    const verify = (n,{cleanupFail=false,scenarioFail=false}={}) => {
      const before = n===1?0:readTrace().length;
      const result = invoke(["evaluate",workspace],{CONTROLLED_CLEANUP_FAIL:cleanupFail?"1":"0",CONTROLLED_SCENARIO_FAIL:scenarioFail?"1":"0"});
      assert.ifError(result.error);
      const good = !cleanupFail&&!scenarioFail;
      assert.equal(result.status,good?0:1,result.stderr);
      assert.equal(ledger().rounds.length,n,"every executed evaluation must have a retained ledger round");
      assert.equal(result.stderr,"");
      const out = JSON.parse(result.stdout);
      const record = ledger().rounds.at(-1);
      assert.deepEqual([out.evaluation,out.stage,out.ok],[n,"scenarios",good]);
      assert.deepEqual([record.ok,record.text,record.scenarios.passed,record.scenarios.total],[good,source,scenarioFail?1:2,2]);
      assert.equal(out.scenarios,scenarioFail?"1/2":"2/2");
      assert.equal(record.scenarios.results.filter(r=>r.ok).length,scenarioFail?1:2);
      assert.deepEqual(out.failed.map(r=>r.name),[...(scenarioFail?["parcel confirmation"]:[]),...(cleanupFail?["fixture cleanup"]:[])]);
      if(cleanupFail){
        assert.match(out.failed.at(-1).why,/fixture cleanup failed/u);
        assert.doesNotMatch(result.stdout+JSON.stringify(record),/synthetic-connection-secret/u);
      }
      assert.deepEqual(readTrace().slice(before).map(x=>x.action),["check","start","lookup","confirm","stop","cleanupTemp"]);
      assert.equal(readTrace()[before].definition,source);
      assert.equal(readTrace()[before+1].definition,source);
      assert.equal(readdirSync(join(workspace,".author-loop")).includes("ledger.lock"),false);
      const report = invoke(["report",workspace]);
      assert.equal(report.status,0,report.stderr);
      const [summary] = JSON.parse(report.stdout);
      assert.equal(summary.evaluations,n);
      assert.equal(summary.succeeded,good);
    };
    verify(1,{cleanupFail:true});
    verify(2,{cleanupFail:true,scenarioFail:true});
    verify(3,{scenarioFail:true});
    verify(4);
  } finally { rmSync(dir,{recursive:true,force:true}); }
});
