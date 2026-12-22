import assert from "node:assert/strict";
import { test } from "node:test";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { startServiceProcess, stopService } from "./service-process.mjs";

const run = (code, timeout = 1500) => startServiceProcess(process.execPath, ["-e", code], {}, timeout);
const ready = { ok: true, event: "listening", address: "127.0.0.1:12345", fingerprint: "a".repeat(64), idWire: "decimal-string-v13", authentication: "jwt-access-token" };
const listening = `console.log(${JSON.stringify(JSON.stringify(ready))});`;

test("ready service drains output and exits on stop", async () => {
  const service = await run(`${listening} console.log("x".repeat(100000)); setInterval(()=>{},1000)`);
  try { assert.equal(service.message.event, "listening"); }
  finally { await stopService(service.child, 100); }
  assert.ok(service.child.exitCode !== null || service.child.signalCode !== null);
});

test("startup failure reaps the spawned process", async () => {
  const dir = mkdtempSync(join(tmpdir(), "aip-process-test-"));
  try {
    for (const [name, output] of [["bad", 'console.log("bad record")'], ["large", 'process.stdout.write("x".repeat(20000))'], ["timeout", ""]]) {
      const file = join(dir, name);
      await assert.rejects(run(`require("node:fs").writeFileSync(${JSON.stringify(file)},String(process.pid)); ${output}; setInterval(()=>{},1000)`, 500));
      const pid = Number(readFileSync(file, "utf8"));
      assert.throws(() => process.kill(pid, 0), { code: "ESRCH" });
    }
  } finally { rmSync(dir, { recursive: true, force: true }); }
});

test("stop escalates when the service ignores SIGTERM", async () => {
  const service = await run(`process.on("SIGTERM",()=>{}); ${listening} setInterval(()=>{},1000)`);
  await stopService(service.child, 100);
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
