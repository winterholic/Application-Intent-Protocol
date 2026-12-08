import assert from "node:assert/strict";
import { test } from "node:test";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { startServiceProcess, stopService } from "./service-process.mjs";

const run = (code, timeout = 1500) => startServiceProcess(process.execPath, ["-e", code], {}, timeout);
const listening = `console.log(JSON.stringify({ok:true,event:"listening"}));`;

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
