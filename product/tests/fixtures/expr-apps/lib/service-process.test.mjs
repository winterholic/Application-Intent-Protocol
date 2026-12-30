import assert from "node:assert/strict";
import { test } from "node:test";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { startServiceProcess, stopService } from "./service-process.mjs";

// The child interpreter may start slowly when the full test runner is busy.
// Use a generous fixture deadline for cases that test records, not timeouts.
const RECORD_TIMEOUT_MS = 20_000;
const FIXTURE_STOP_GRACE_MS = 3_000;
const run = (code, timeout = RECORD_TIMEOUT_MS) => startServiceProcess(process.execPath, ["-e", code], {}, timeout);
const ready = { ok: true, event: "listening", address: "127.0.0.1:12345", fingerprint: "a".repeat(64), idWire: "decimal-string-v13", authentication: "jwt-access-token" };
const listening = `console.log(${JSON.stringify(JSON.stringify(ready))});`;

test("ready service drains output and exits on stop", async () => {
  const service = await run(`${listening} console.log("x".repeat(100000)); setInterval(()=>{},1000)`);
  try { assert.equal(service.message.event, "listening"); }
  finally { await stopService(service.child, FIXTURE_STOP_GRACE_MS); }
  assert.ok(service.child.exitCode !== null || service.child.signalCode !== null);
});

test("invalid startup records reject for the expected reason and reap the process", async () => {
  const dir = mkdtempSync(join(tmpdir(), "aip-process-test-"));
  try {
    for (const [name, output, error] of [
      ["bad", 'console.log("bad record")', /invalid or refused service readiness record/],
      ["large", 'process.stdout.write("x".repeat(20000))', /oversized service readiness record/],
    ]) {
      const file = join(dir, name);
      await assert.rejects(run(`require("node:fs").writeFileSync(${JSON.stringify(file)},String(process.pid)); ${output}; setInterval(()=>{},1000)`), error);
      const pid = Number(readFileSync(file, "utf8"));
      assert.throws(() => process.kill(pid, 0), { code: "ESRCH" });
    }
  } finally { rmSync(dir, { recursive: true, force: true }); }
});

test("startup timeout reaps a child that never publishes readiness", async () => {
  const dir = mkdtempSync(join(tmpdir(), "aip-process-timeout-"));
  try {
    const file = join(dir, "timeout");
    // A shell builtin records the PID before exec'ing a silent process. Avoid
    // spending most of the timeout on Node startup; exec keeps a single PID.
    await assert.rejects(startServiceProcess("/bin/sh", ["-c", 'printf "%s" "$$" > "$1"; exec sleep 60', "sh", file], {}, 3000),
                         /service readiness deadline exceeded/);
    const pid = Number(readFileSync(file, "utf8"));
    assert.throws(() => process.kill(pid, 0), { code: "ESRCH" });
  } finally { rmSync(dir, { recursive: true, force: true }); }
});

test("stop escalates when the service ignores SIGTERM", async () => {
  const service = await run(`process.on("SIGTERM",()=>{}); ${listening} setInterval(()=>{},1000)`);
  await stopService(service.child, FIXTURE_STOP_GRACE_MS);
  assert.equal(service.child.signalCode, "SIGKILL");
});

test("spawn errors reject instead of waiting for readiness", async () => {
  await assert.rejects(startServiceProcess("/nonexistent/aip-fixture", [], {}, 1500), /service process error/);
});

test("readiness refuses invalid addresses and incomplete contract identity", async () => {
  for (const override of [
    { ok: "true" }, { address: "example.test:443" }, { address: "127.0.0.1:0" },
    { address: "127.0.0.1:65536" }, { address: "127.0.0.1:01" }, { fingerprint: "bad" },
    { idWire: "safe-number-v13" }, { authentication: "none" }, { event: "starting" },
    { address: "127.0.0.1:123\n" }, { fingerprint: "a".repeat(64) + "\n" },
  ]) {
    const record = JSON.stringify({ ...ready, ...override });
    await assert.rejects(run(`console.log(${JSON.stringify(record)}); setInterval(()=>{},1000)`),
                         /invalid or refused service readiness record/);
  }
});

async function startBytes(bytes) {
  const code = `process.stdout.write(Buffer.from(${JSON.stringify(bytes.toString('base64'))}, 'base64')); setInterval(()=>{},1000)`;
  return startServiceProcess(process.execPath, ["-e", code], {}, RECORD_TIMEOUT_MS);
}
async function refuses(bytes, pattern) {
  let service;
  try { await assert.rejects(async () => { service = await startBytes(bytes); }, pattern); }
  finally { if (service) await stopService(service.child, FIXTURE_STOP_GRACE_MS); }
}
test("readiness bounds are measured in UTF-8 bytes", async () => {
  await refuses(Buffer.from(JSON.stringify({...ready, note: "한".repeat(6000)}) + "\n"), /oversized service readiness record/);
});
test("readiness rejects invalid UTF-8 instead of replacement-decoding it", async () => {
  const bytes = Buffer.concat([Buffer.from(JSON.stringify({...ready, note: ""}).slice(0,-2)), Buffer.from([0xff]), Buffer.from('"}\n')]);
  await refuses(bytes, /invalid or refused service readiness record/);
});
test("readiness accepts a valid split multibyte record at the exact byte limit and drains the suffix", async () => {
  const prefix = Buffer.from(JSON.stringify({...ready, note: "한"}).slice(0,-2));
  const bytes = Buffer.concat([prefix, Buffer.from("x".repeat(16*1024 - prefix.length - 2) + '"}')]);
  assert.equal(bytes.length, 16*1024);
  const code = `const bytes=Buffer.from(${JSON.stringify(bytes.toString('base64'))},'base64'); const cut=bytes.indexOf(0xed)+1; process.stdout.write(bytes.subarray(0,cut)); setTimeout(()=>{process.stdout.write(bytes.subarray(cut));process.stdout.write("\\n"+"x".repeat(100000));},20);setInterval(()=>{},1000)`;
  const service = await startServiceProcess(process.execPath,["-e",code],{},RECORD_TIMEOUT_MS);
  try { assert.ok(service.message.note.startsWith("한")); } finally { await stopService(service.child, FIXTURE_STOP_GRACE_MS); }
});
