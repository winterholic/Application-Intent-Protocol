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

// Historical accepted ledgers may have a digest but no persisted source text.
// A resumed author must compare the exact prior revision, not invent a diff.
test("historical author rounds resume from exact recoverable previous bytes", { skip: process.platform==="win32" }, async t=>{
  const old="actor principal\r\n// prior author revision 한글😀\r\n";
  const next="actor principal\n// next author revision\n";
  for(const scenario of ["current","starter","earlier round"])await t.test(scenario,()=>{
    const w=isolatedWorkspace();
    try{
      const saved=join(w.workspace,".author-loop/ledger.json");
      const starter=readFileSync(w.live,"utf8");
      if(scenario==="earlier round"){
        writeFileSync(w.live,old);
        feedback(w.invoke(["evaluate",w.workspace],{AIP_CHECK_MODE:"diagnostic"}));
        writeFileSync(w.live,next);
        feedback(w.invoke(["evaluate",w.workspace],{AIP_CHECK_MODE:"diagnostic"}));
        writeFileSync(w.live,old);
      }else if(scenario==="current")writeFileSync(w.live,old);
      feedback(w.invoke(["evaluate",w.workspace],{AIP_CHECK_MODE:"diagnostic"}));
      const ledger=w.ledger();const previous=ledger.rounds.at(-1);
      assert.equal(previous.sha256,digest(scenario==="starter"?starter:old));
      delete previous.text;
      // Old ledgers without the richer task pin remain accepted; do not
      // retroactively claim that earlier rounds were verified against it.
      delete ledger.taskRevision;
      writeFileSync(saved,JSON.stringify(ledger));
      if(scenario!=="current")writeFileSync(w.live,next);
      const expected=readFileSync(w.live,"utf8");
      const before=w.checked().length;
      const out=feedback(w.invoke(["evaluate",w.workspace],{AIP_CHECK_MODE:"diagnostic"}));
      assert.equal(out.evaluation,ledger.rounds.length+1);
      if(scenario==="current")assert.deepEqual(out.editLinesSincePrevious,{added:0,removed:0});
      if(scenario==="earlier round")assert.deepEqual(out.editLinesSincePrevious,{added:1,removed:1});
      if(scenario==="starter"){
        const {added,removed}=out.editLinesSincePrevious;
        // The original starter includes a multi-line task; compute the
        // independent multiset for the expected comparison, not current file twice.
        const lines=s=>s.split("\n").map(l=>l.trimEnd()).filter(l=>l.trim());
        const only=(a,b)=>{const remaining=[...lines(b)];let n=0;for(const line of lines(a)){const i=remaining.indexOf(line);if(i<0)n++;else remaining.splice(i,1);}return n;};
        assert.deepEqual({added,removed},{added:only(expected,starter),removed:only(starter,expected)});
      }
      assert.equal(w.checked().length,before+1);
      assert.equal(w.checked().at(-1).sha,digest(expected));
      const after=w.ledger();assert.equal(after.taskRevision,undefined);
      assert.deepEqual(after.rounds.slice(0,-1),ledger.rounds,"historical evidence is not rewritten");
      assert.equal(after.rounds.at(-1).text,expected);
      assert.equal(after.rounds.at(-1).sha256,digest(expected));
      w.clean();
    }finally{rmSync(w.temp,{recursive:true,force:true});}
  });
});

test("unavailable previous author bytes refuse explicitly without evaluating or rewriting evidence", { skip: process.platform==="win32" },async t=>{
  for(const scenario of ["different current draft","noncanonical legacy digest","mismatching earlier revision"])await t.test(scenario,()=>{
    const w=isolatedWorkspace();
    try{
      const saved=join(w.workspace,".author-loop/ledger.json");
      const old="actor principal\n// missing previous source\n";
      const next="actor principal\n// new draft\n";
      if(scenario==="mismatching earlier revision"){
        writeFileSync(w.live,next);
        feedback(w.invoke(["evaluate",w.workspace],{AIP_CHECK_MODE:"diagnostic"}));
      }
      writeFileSync(w.live,old);
      feedback(w.invoke(["evaluate",w.workspace],{AIP_CHECK_MODE:"diagnostic"}));
      const ledger=w.ledger(),previous=ledger.rounds.at(-1);delete previous.text;
      if(scenario==="noncanonical legacy digest")previous.sha256="historical-revision-label";
      writeFileSync(saved,JSON.stringify(ledger));
      writeFileSync(w.live,next);
      const before=readFileSync(saved),checks=w.checked().length;
      const refusal=w.invoke(["evaluate",w.workspace],{AIP_CHECK_MODE:"diagnostic"});
      assert.ifError(refusal.error);assert.notEqual(refusal.status,0);
      assert.match(refusal.stderr,/previous revision source unavailable/i);
      assert.match(refusal.stderr,/restore|initialize/i);
      assert.equal(w.checked().length,checks,"no compiler for an unaccountable edit baseline");
      assert.deepEqual(readFileSync(saved),before);
      assert.equal(readFileSync(w.live,"utf8"),next);
      w.clean();
    }finally{rmSync(w.temp,{recursive:true,force:true});}
  });
});

// The existing source-digest gate still rejects an earlier entry that merely
// asserts a matching digest while retaining different bytes.
test("historical resume never trusts an earlier source with an inconsistent digest", { skip: process.platform==="win32" },()=>{
  const w=isolatedWorkspace();
  try{
    const saved=join(w.workspace,".author-loop/ledger.json");
    writeFileSync(w.live,"actor principal\n// first draft\n");
    feedback(w.invoke(["evaluate",w.workspace],{AIP_CHECK_MODE:"diagnostic"}));
    writeFileSync(w.live,"actor principal\n// second draft\n");
    feedback(w.invoke(["evaluate",w.workspace],{AIP_CHECK_MODE:"diagnostic"}));
    const ledger=w.ledger();const previous=ledger.rounds.at(-1);delete previous.text;
    ledger.rounds[0].sha256=previous.sha256;
    writeFileSync(saved,JSON.stringify(ledger));
    const before=readFileSync(saved),checks=w.checked().length;
    const refusal=w.invoke(["evaluate",w.workspace],{AIP_CHECK_MODE:"diagnostic"});
    assert.ifError(refusal.error);assert.notEqual(refusal.status,0);
    assert.match(refusal.stderr,/round 1 source digest/);
    assert.deepEqual(readFileSync(saved),before);assert.equal(w.checked().length,checks);w.clean();
  }finally{rmSync(w.temp,{recursive:true,force:true});}
});

test("historical resume distinguishes canonical UTF-8 from replacement-decoded starter bytes", { skip: process.platform==="win32" },async t=>{
  for(const corrupt of [false,true])await t.test(corrupt?"invalid raw starter":"exact U+FFFD starter",()=>{
    const w=isolatedWorkspace();
    try{
      const saved=join(w.workspace,".author-loop/ledger.json");
      const pinned=join(w.workspace,".author-loop/start.aip");
      const prior="actor principal\n// historical \uFFFD\n";
      const draft="actor principal\n// new draft\n";
      writeFileSync(w.live,prior);
      feedback(w.invoke(["evaluate",w.workspace],{AIP_CHECK_MODE:"diagnostic"}));
      const ledger=w.ledger();delete ledger.taskRevision;
      ledger.startSha256=digest(prior);delete ledger.rounds.at(-1).text;
      writeFileSync(saved,JSON.stringify(ledger));
      const raw=corrupt?Buffer.concat([Buffer.from("actor principal\n// historical "),Buffer.from([0xff]),Buffer.from("\n")]):Buffer.from(prior);
      assert.equal(raw.toString("utf8"),prior);
      assert.equal(digest(raw)===ledger.startSha256,!corrupt);
      writeFileSync(pinned,raw);writeFileSync(w.live,draft);
      const before=readFileSync(saved),checks=w.checked().length;
      const result=w.invoke(["evaluate",w.workspace],{AIP_CHECK_MODE:"diagnostic"});
      if(corrupt){
        assert.ifError(result.error);assert.notEqual(result.status,0);
        assert.match(result.stderr,/initial revision must be valid UTF-8/);
        assert.equal(w.checked().length,checks);assert.deepEqual(readFileSync(saved),before);
      }else{
        const out=feedback(result);
        assert.deepEqual(out.editLinesSincePrevious,{added:1,removed:1});
        assert.equal(w.checked().length,checks+1);
        assert.deepEqual(w.ledger().rounds.slice(0,-1),ledger.rounds);
      }
      assert.deepEqual(readFileSync(pinned),raw);assert.equal(readFileSync(w.live,"utf8"),draft);w.clean();
    }finally{rmSync(w.temp,{recursive:true,force:true});}
  });
});

test("historical resume refuses unpaired surrogate source despite matching replacement digest", { skip: process.platform==="win32" },async t=>{
  for(const where of ["last round","earlier round"])await t.test(where,()=>{
    const w=isolatedWorkspace();
    try{
      const saved=join(w.workspace,".author-loop/ledger.json");
      const prior="actor principal\n// historical \uFFFD\n";
      const malformed="actor principal\n// historical \uD800\n";
      const draft="actor principal\n// new draft\n";
      assert.notEqual(malformed,prior);assert.equal(digest(malformed),digest(prior));
      writeFileSync(w.live,prior);
      feedback(w.invoke(["evaluate",w.workspace],{AIP_CHECK_MODE:"diagnostic"}));
      if(where==="earlier round")feedback(w.invoke(["evaluate",w.workspace],{AIP_CHECK_MODE:"diagnostic"}));
      const ledger=w.ledger();
      ledger.rounds[0].text=malformed;
      if(where==="earlier round")delete ledger.rounds.at(-1).text;
      writeFileSync(saved,JSON.stringify(ledger));writeFileSync(w.live,draft);
      const before=readFileSync(saved),checks=w.checked().length;
      const refusal=w.invoke(["evaluate",w.workspace],{AIP_CHECK_MODE:"diagnostic"});
      assert.ifError(refusal.error);assert.notEqual(refusal.status,0);
      assert.match(refusal.stderr,/previous revision source unavailable/i);
      assert.equal(w.checked().length,checks);assert.deepEqual(readFileSync(saved),before);
      assert.equal(readFileSync(w.live,"utf8"),draft);w.clean();
    }finally{rmSync(w.temp,{recursive:true,force:true});}
  });
});
