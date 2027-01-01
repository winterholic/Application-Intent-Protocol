import assert from "node:assert/strict";
import {EventEmitter} from "node:events";
import {spawn,spawnSync} from "node:child_process";
import {fileURLToPath} from "node:url";
import {test} from "node:test";
import {finalizeDrill, rollbackBinaryOutcome, startService, stopOwnedService, upgradeJobResultOutcome} from "../tools/upgrade-drill.mjs";

const storedJob = {id: "job-1", state: "SUCCEEDED", output: {length: 3}, deployment: "old-deployment", contract: "old-contract"};
const resultSnapshot = (overrides = {}) => ({before: storedJob, after: structuredClone(storedJob), deployment: "old-deployment", contract: "old-contract", ...overrides});

test("upgraded jobs preserve stored results while refusing a changed deployment or contract", () => {
  for (const change of [{deployment: "new-deployment"}, {contract: "new-contract"}]) {
    assert.deepEqual(
      upgradeJobResultOutcome({ok: false, code: "WIRE.DEPLOYMENT_CHANGED"}, resultSnapshot(change)),
      {storedResultPreserved: true, resultReadable: false, resultRefusedWith: "WIRE.DEPLOYMENT_CHANGED"},
    );
    assert.throws(() => upgradeJobResultOutcome({ok: true, output: {length: 3}}, resultSnapshot(change)), /new-job-result/);
    assert.throws(() => upgradeJobResultOutcome({ok: false, code: "WIRE.DB_UNAVAILABLE"}, resultSnapshot(change)), /new-job-result/);
    assert.throws(() => upgradeJobResultOutcome({ok: false, code: "WIRE.DEPLOYMENT_CHANGED", output: {length: 3}}, resultSnapshot(change)), /new-job-result/);
  }
});

test("unchanged job bindings require the original result and upgrades cannot mutate stored jobs", () => {
  assert.deepEqual(
    upgradeJobResultOutcome({ok: true, output: {length: 3}}, resultSnapshot()),
    {storedResultPreserved: true, resultReadable: true, resultRefusedWith: null},
  );
  assert.throws(() => upgradeJobResultOutcome({ok: false, code: "WIRE.DEPLOYMENT_CHANGED"}, resultSnapshot()), /new-job-result/);
  assert.throws(() => upgradeJobResultOutcome({ok: true, output: {length: 4}}, resultSnapshot()), /new-job-result/);
  for (const mutation of [{output: null}, {state: "QUEUED"}, {deployment: "new-deployment"}, {contract: "new-contract"}]) {
    assert.throws(() => upgradeJobResultOutcome({ok: false, code: "WIRE.DEPLOYMENT_CHANGED"}, resultSnapshot({deployment: "new-deployment", after: {...storedJob, ...mutation}})), /new-job-preservation/);
  }
});

test("rollback accepts only the schema mismatch refusal while preserving a successful old-binary path", async () => {
  await assert.rejects(
    rollbackBinaryOutcome({started: false, code: "WIRE.INTERNAL"}),
    /WIRE\.SCHEMA_MISMATCH/,
  );
  assert.deepEqual(
    await rollbackBinaryOutcome({started: false, code: "WIRE.SCHEMA_MISMATCH"}),
    {started: false, failedClosedWith: "WIRE.SCHEMA_MISMATCH"},
  );
  const successful = await rollbackBinaryOutcome(
    {started: true, address: "127.0.0.1:1", child: {}},
    {call: async () => ({ok: true, rows: [{id: 11, checked: true}, {id: 12, checked: true}], replayed: true})},
  );
  assert.deepEqual(successful, {started: true, readsUpgradedData: true, replaysNewBinaryWrite: true});
});

test("cleanup failure makes a successful drill nonzero and preserves an earlier failure", async () => {
  const report = {ok: true, stages: {restore: {ok: true}}};
  await finalizeDrill(report, {
    cleanup: async () => { throw Object.assign(new Error("permission denied"), {stage: "cleanup-schema"}); },
    removeWorkDir: async () => {},
  });
  assert.equal(report.ok, false);
  assert.deepEqual(report.cleanupFailed, [{stage: "cleanup-schema", message: "permission denied"}]);
  assert.deepEqual(report.failure, report.cleanupFailed[0]);
  assert.equal(report.exitCode, 1);

  const failed = {ok: false, failure: {stage: "restore-read", message: "original failure"}};
  await finalizeDrill(failed, {
    cleanup: async () => { throw new Error("secondary cleanup failure"); },
    removeWorkDir: async () => {},
  });
  assert.deepEqual(failed.failure, {stage: "restore-read", message: "original failure"});
  assert.equal(failed.cleanupFailed[0].message, "secondary cleanup failure");
  assert.equal(failed.exitCode, 1);
});

test("finalization stops every started drill child after a rollback request error and continues cleanup", async () => {
  const rollbackChild = {name: "rollback-a-old-service"};
  const refusedChild = {name: "unexpected-pre-apply-service"};
  const restoreChild = {name: "restore-b-old-service"};
  await assert.rejects(
    rollbackBinaryOutcome(
      {started: true, address: "127.0.0.1:1", child: rollbackChild},
      {call: async () => { throw new Error("read connection reset"); }},
    ),
    /read connection reset/,
  );

  const ownedChildren = new Set([rollbackChild, refusedChild, restoreChild]);
  const stopAttempts = [];
  const cleanupAttempts = [];
  const report = {ok: false, failure: {stage: "rollback-binary", message: "read connection reset"}};
  await finalizeDrill(report, {
    ownedChildren,
    stopService: async (child) => {
      stopAttempts.push(child);
      if (child === rollbackChild) throw new Error("SIGTERM wait failed");
    },
    cleanup: async () => cleanupAttempts.push("schema"),
    cleanupInfra: async () => cleanupAttempts.push("infra"),
    removeWorkDir: async () => cleanupAttempts.push("tempdir"),
  });

  assert.deepEqual(stopAttempts, [rollbackChild, refusedChild, restoreChild]);
  assert.deepEqual(cleanupAttempts, ["schema", "infra", "tempdir"]);
  assert.deepEqual(report.cleanupFailed, [{stage: "cleanup-service", message: "SIGTERM wait failed"}]);
  assert.deepEqual(report.failure, {stage: "rollback-binary", message: "read connection reset"});
  assert.equal(report.exitCode, 1);
});

test("started rollback child stays owned across request and stop errors until main finalization retries it", async () => {
  const ownedChildren = new Set();
  const stdout = new EventEmitter();
  const stderr = new EventEmitter();
  stdout.setEncoding = () => {};
  stderr.setEncoding = () => {};
  const child = Object.assign(new EventEmitter(), {stdout, stderr, exitCode: null, signalCode: null});
  const startPromise = startService("old-aip", "app.aip", "service.json", "rollback-binary", {
    ownedChildren,
    spawnProcess: () => child,
  });
  queueMicrotask(() => stdout.emit("data", '{"ok":true,"event":"listening","address":"127.0.0.1:44123"}\n'));
  const started = await startPromise;
  assert.equal(started.started, true);
  assert.equal(ownedChildren.has(child), true);

  const report = {ok: false, failure: {stage: "rollback-binary", message: "read connection reset"}};
  await assert.rejects(
    rollbackBinaryOutcome(started, {call: async () => { throw new Error("read connection reset"); }}),
    /read connection reset/,
  );
  let stopAttempts = 0;
  await assert.rejects(
    stopOwnedService(ownedChildren, child, async () => {
      stopAttempts++;
      throw new Error("SIGTERM wait failed");
    }),
    /SIGTERM wait failed/,
  );
  assert.equal(ownedChildren.has(child), true);

  const finalStopAttempts = [];
  const cleanupAttempts = [];
  await finalizeDrill(report, {
    ownedChildren,
    stopService: async (ownedChild) => finalStopAttempts.push(ownedChild),
    cleanup: async () => cleanupAttempts.push("schema"),
    cleanupInfra: async () => cleanupAttempts.push("infra"),
    removeWorkDir: async () => cleanupAttempts.push("tempdir"),
  });
  assert.equal(stopAttempts, 1);
  assert.deepEqual(finalStopAttempts, [child]);
  assert.equal(ownedChildren.has(child), false);
  assert.deepEqual(cleanupAttempts, ["schema", "infra", "tempdir"]);
  assert.equal(report.failure.message, "read connection reset");
  assert.equal(report.exitCode, 1);
});

test("successful rollback request checks stop the exact started child and leave no owned process", async () => {
  const ownedChildren = new Set();
  const stdout = new EventEmitter();
  const stderr = new EventEmitter();
  stdout.setEncoding = () => {};
  stderr.setEncoding = () => {};
  const child = Object.assign(new EventEmitter(), {stdout, stderr, exitCode: null, signalCode: null});
  const startPromise = startService("old-aip", "app.aip", "service.json", "rollback-binary", {
    ownedChildren,
    spawnProcess: () => child,
  });
  queueMicrotask(() => stdout.emit("data", '{"ok":true,"event":"listening","address":"127.0.0.1:44124"}\n'));
  const started = await startPromise;
  const result = await rollbackBinaryOutcome(started, {
    call: async (_base, _token, _fingerprint, path) => path === "/read"
      ? {ok: true, rows: [{id: 11, checked: true}, {id: 12, checked: true}]}
      : {ok: true, replayed: true},
  });
  const stopAttempts = [];
  await stopOwnedService(ownedChildren, child, async (ownedChild) => stopAttempts.push(ownedChild));
  assert.deepEqual(result, {started: true, readsUpgradedData: true, replaysNewBinaryWrite: true});
  assert.deepEqual(stopAttempts, [child]);
  assert.equal(ownedChildren.size, 0);
  const report = await finalizeDrill({ok: true}, {
    ownedChildren,
    cleanup: async () => {},
    cleanupInfra: async () => {},
    removeWorkDir: async () => {},
  });
  assert.equal(report.exitCode, 0);
});

test("startup waits for drained refusal diagnostics and owns no failed child", async () => {
  const ownedChildren = new Set();
  const result = await startService("fixture", "app.aip", "service.json", "refusal", {
    ownedChildren,
    spawnProcess: () => spawn(process.execPath, ["-e", 'process.stdout.write(JSON.stringify({ok:false,code:"WIRE.SCHEMA_MISMATCH"})+"\\n"); setTimeout(()=>{process.stderr.write("aip service migrate"); process.exitCode=1}, 20)'], {stdio:["ignore","pipe","pipe"]}),
  });
  assert.equal(result.started, false);
  assert.equal(result.code, "WIRE.SCHEMA_MISMATCH");
  assert.match(result.errors, /aip service migrate/);
  assert.equal(ownedChildren.size, 0);
});

test("spawn failure and partial output fail promptly without leaving an owned process", async () => {
  const ownedChildren = new Set();
  const missing = await startService("fixture", "app.aip", "service.json", "missing", {
    ownedChildren, spawnProcess: () => spawn("/nonexistent-aip-drill-fixture/binary", [], {stdio:["ignore","pipe","pipe"]}),
  });
  assert.equal(missing.code, "SPAWN_FAILED");
  assert.equal(ownedChildren.size, 0);
  const partial = await startService("fixture", "app.aip", "service.json", "partial", {
    ownedChildren, spawnProcess: () => spawn(process.execPath, ["-e", 'process.stdout.write("{"); process.exitCode=1'], {stdio:["ignore","pipe","pipe"]}),
  });
  assert.equal(partial.code, "BAD_OUTPUT");
  assert.equal(ownedChildren.size, 0);
});

test("startup rejects off-host, invalid-port and oversized announcements", async () => {
  for (const announcement of [
    JSON.stringify({ok:true,event:"listening",address:"example.invalid:80"}),
    JSON.stringify({ok:true,event:"listening",address:"127.0.0.1:65536"}),
    JSON.stringify({ok:true,event:"listening",address:"127.0.0.1:0"}),
    JSON.stringify({ok:true,event:"listening",address:"127.0.0.1:1234\n"}),
    "x".repeat(65_537),
  ]) {
    const ownedChildren = new Set();
    const outcome = await startService("fixture", "app.aip", "service.json", "bad", {
      ownedChildren, spawnProcess: () => spawn(process.execPath, ["-e", 'process.stdout.write(process.argv[1]+"\\n"); setInterval(()=>{},1000)', announcement], {stdio:["ignore","pipe","pipe"]}),
    });
    assert.equal(outcome.code, "BAD_OUTPUT");
    assert.equal(ownedChildren.size, 0);
    assert.ok(outcome.child.exitCode !== null || outcome.child.signalCode !== null);
  }
});

test("upgrade help and malformed selections stop before the DB guard",()=>{
  const env=Object.fromEntries(Object.entries(process.env).filter(([name])=>!name.startsWith("PG")&&!name.startsWith("AIP_TEST_DATABASE")&&name!=="AIP_TEST_ADMIN_URL"));
  const cli=fileURLToPath(new URL("../tools/upgrade-drill.mjs",import.meta.url));
  const invoke=args=>spawnSync(process.execPath,[cli,...args],{env,encoding:"utf8",timeout:5000});
  const help=invoke(["--help"]);assert.equal(help.status,0,help.stderr);assert.match(help.stdout,/usage:/);
  for(const args of [[],["--old-bin","--new-bin"],["--old-bin","a","--old-bin","b","--new-bin","c"],["--workers","ruby"]]){
    const out=invoke(args);assert.equal(out.status,1);assert.equal(JSON.parse(out.stderr).failure.stage,"arguments");
  }
  const noDb=invoke(["--old-bin","old","--new-bin","new"]);assert.equal(noDb.status,1);assert.equal(JSON.parse(noDb.stderr).failure.stage,"database");
});
