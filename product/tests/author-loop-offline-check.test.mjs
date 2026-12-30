// Local author-loop orchestration proof. The child process is a controlled check-output fixture, NOT an AIP compiler.
import assert from "node:assert/strict";
import { chmodSync, existsSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { scenarios } from "../../tools/author-loop/tasks/notes-archive/oracle.mjs";

const root = join(import.meta.dirname, "../..");
const evaluateScript = join(root, "tools/author-loop/eval.mjs");
const digest = (data) => createHash("sha256").update(data).digest("hex");

function envWithoutDatabase() {
  return Object.fromEntries(Object.entries(process.env).filter(([key]) =>
    !key.startsWith("PG") && !["AIP_TEST_DATABASE_URL", "AIP_TEST_DATABASE", "AIP_TEST_ADMIN_URL"].includes(key)));
}

function isolatedWorkspace() {
  const temp = mkdtempSync(join(tmpdir(),"aip-author-offline-"));
  const compiler = join(temp,"controlled-check.mjs");
  const trace = join(temp,"check-trace.jsonl");
  const workspace = join(temp,"workspace");
  // This process verifies invocation and emits controlled result shapes only.
  // It does not parse AIP or run PostgreSQL, a service, a Worker, or a CLI.
  writeFileSync(compiler, `#!/usr/bin/env node
import assert from "node:assert/strict";
import { appendFileSync, readFileSync, writeFileSync } from "node:fs";
import { createHash } from "node:crypto";
const [service, check, file, ...rest] = process.argv.slice(2);
assert.deepEqual([service,check,...rest],["service","check"]);
const source = readFileSync(file);
appendFileSync(process.env.AIP_CHECK_TRACE, JSON.stringify({file,cwd:process.cwd(),sha:createHash("sha256").update(source).digest("hex")})+"\\n");
if (process.env.AIP_CHECK_LIVE) writeFileSync(process.env.AIP_CHECK_LIVE,"actor principal\\n// concurrent later revision\\n");
switch(process.env.AIP_CHECK_MODE){
  case "diagnostic":
    process.stderr.write(JSON.stringify({ok:false,code:"BAD_DEFINITION",diagnostics:[{code:"DEF.UNKNOWN_FIELD",line:2,column:3,message:"controlled invalid field",help:"fix: use the declared field"}]}));
    process.exit(1);
  case "plain-failure":
    process.stderr.write("controlled non-JSON failure");
    process.exit(1);
  case "success":
    console.log(JSON.stringify({ok:true,executionDigest:"a".repeat(64),advisories:[{code:"DEF.ADVISORY",line:1,message:"controlled advisory"}]}));
    break;
  case "malformed-success":
    console.log(JSON.stringify({ok:false,message:"not an accepted check"}));
    break;
  default:
    throw new Error("unexpected fixture mode");
}
`);
  chmodSync(compiler,0o700);
  const invoke = (args, extras = {}) => spawnSync(process.execPath,[evaluateScript,...args],{
    cwd:root,encoding:"utf8",timeout:10_000,
    env:{...envWithoutDatabase(),AIP_BIN:compiler,AIP_CHECK_TRACE:trace,...extras},
  });
  const initialized = invoke(["init","notes-archive",workspace,"--agent","offline-check-test"]);
  assert.ifError(initialized.error);
  assert.equal(initialized.status,0,initialized.stderr);
  return {
    temp,workspace,trace,invoke,
    live:join(workspace,"app.aip"),
    ledger:()=>JSON.parse(readFileSync(join(workspace,".author-loop","ledger.json"),"utf8")),
    checked:()=>existsSync(trace)?readFileSync(trace,"utf8").trim().split("\n").map(line=>JSON.parse(line)):[],
    clean() {
      const files=readdirSync(join(workspace,".author-loop"));
      assert.equal(files.includes("ledger.lock"),false);
      assert.equal(files.some(x=>x.startsWith("revision-")),false);
    },
  };
}

function feedback(result) {
  assert.ifError(result.error);
  assert.equal(result.status,1,result.stderr || result.stdout);
  return JSON.parse(result.stdout);
}

test("offline rejected definition reaches compiler diagnostic process and preserves the exact captured revision", { skip: process.platform==="win32" }, () => {
  const w=isolatedWorkspace();
  try {
    const original=Buffer.from("actor principal\n// controlled invalid draft\n");
    writeFileSync(w.live,original);
    const result=w.invoke(["evaluate",w.workspace],{AIP_CHECK_MODE:"diagnostic",AIP_CHECK_LIVE:w.live});
    assert.equal(w.checked().length,1,"offline compiler must run before the DB-only fixture");
    const out=feedback(result);
    assert.deepEqual([out.evaluation,out.ok,out.stage],[1,false,"check"]);
    assert.deepEqual(out.diagnostics,[{code:"DEF.UNKNOWN_FIELD",line:2,column:3,message:"controlled invalid field",help:"fix: use the declared field"}]);
    const [checked]=w.checked(),[round]=w.ledger().rounds;
    assert.equal(checked.cwd,root);
    assert.match(checked.file,/\.author-loop[/\\\\]revision-[^/\\\\]+[/\\\\]app\.aip$/);
    assert.equal(existsSync(checked.file),false);
    assert.equal(checked.sha,digest(original));
    assert.equal(round.sha256,digest(original));
    assert.equal(round.text,original.toString());
    assert.notEqual(readFileSync(w.live,"utf8"),round.text);
    w.clean();
    const report=w.invoke(["report",w.workspace]);
    assert.equal(report.status,0,report.stderr);
    const [summary]=JSON.parse(report.stdout);
    assert.deepEqual(summary.failedStages,["check"]);
    assert.ok(round.durationMs > 0, "the real controlled compiler process consumed measurable time");
    assert.equal(summary.wallClockMs, Date.parse(round.at) - Date.parse(w.ledger().startedAt) + round.durationMs,
                 "measured wall time must include the final evaluation, not stop at its start");
  } finally { rmSync(w.temp,{recursive:true,force:true}); }
});

test("accepted compiler check still fails closed at actual database fixture guard and records scenario setup", { skip: process.platform==="win32" }, () => {
  const w=isolatedWorkspace();
  try {
    const result=w.invoke(["evaluate",w.workspace],{AIP_CHECK_MODE:"success"});
    assert.equal(w.checked().length,1,"compiler must run before scenario setup");
    const out=feedback(result);
    assert.deepEqual([out.evaluation,out.ok,out.stage],[1,false,"scenarios"]);
    assert.equal(out.scenarios,`0/${scenarios.length}`);
    assert.deepEqual(out.advisories,[{code:"DEF.ADVISORY",line:1,message:"controlled advisory"}]);
    assert.equal(out.failed.length,1);
    assert.equal(out.failed[0].name,"service start and schema/seed");
    assert.match(out.failed[0].why,/AIP_TEST_DATABASE_URL is required; refusing PostgreSQL defaults/u);
    const [round]=w.ledger().rounds;
    assert.equal(round.ok,false);
    assert.equal(round.scenarios.passed,0);
    assert.equal(round.scenarios.total,scenarios.length);
    w.clean();
    const report=w.invoke(["report",w.workspace]);
    assert.equal(report.status,0,report.stderr);
    const [summary]=JSON.parse(report.stdout);
    assert.equal(summary.succeeded,false);
    assert.deepEqual(summary.failedStages,["scenarios"]);
  } finally { rmSync(w.temp,{recursive:true,force:true}); }
});

test("check process failures and malformed success become honest recorded check feedback", { skip: process.platform==="win32" }, async (t) => {
  for (const [label, extras, expected, invocations] of [
    ["non-JSON rejection",{AIP_CHECK_MODE:"plain-failure"},/controlled non-JSON failure/u,1],
    ["malformed success",{AIP_CHECK_MODE:"malformed-success"},/malformed success JSON/u,1],
    ["missing compiler",null,/cannot start or finish compiler check/u,0],
  ]) {
    await t.test(label,()=>{
      const w=isolatedWorkspace();
      try {
        const result=w.invoke(["evaluate",w.workspace],extras ?? {AIP_BIN:join(w.temp,"missing-compiler")});
        const out=feedback(result);
        assert.deepEqual([out.ok,out.stage],[false,"check"]);
        assert.equal(out.diagnostics[0].code,"CHECK_FAILED");
        assert.match(out.diagnostics[0].message,expected);
        assert.equal(w.checked().length,invocations);
        assert.equal(w.ledger().rounds.length,1);
        assert.equal(w.ledger().rounds[0].ok,false);
        w.clean();
      } finally { rmSync(w.temp,{recursive:true,force:true}); }
    });
  }
});
