import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { test } from "node:test";

test("smoke refuses a missing explicit packaged definition before SDK build or DB access", () => {
  const env = Object.fromEntries(Object.entries(process.env).filter(([name]) => !name.startsWith("PG")));
  env.AIP_TEST_DATABASE_URL = "host=127.0.0.1 port=65432 dbname=aip_test_unused user=fixture";
  const result = spawnSync(process.execPath, [fileURLToPath(new URL("../tools/smoke.mjs", import.meta.url)), "--app-definition", "/nonexistent-aip-packaged-definition/app.aip"], { env, encoding: "utf8", timeout: 5000 });
  assert.equal(result.error, undefined);
  assert.equal(result.status, 1);
  assert.equal(JSON.parse(result.stderr).code, "APP_MISSING");
});

test("smoke help and invalid arguments do not require a database or compiler",()=>{
  const env=Object.fromEntries(Object.entries(process.env).filter(([name])=>!name.startsWith("PG")&&!name.startsWith("AIP_TEST_DATABASE")&&name!=="AIP_TEST_ADMIN_URL"));
  const cli=fileURLToPath(new URL("../tools/smoke.mjs",import.meta.url));
  const invoke=args=>spawnSync(process.execPath,[cli,...args],{env,encoding:"utf8",timeout:5000});
  const help=invoke(["--help"]);assert.equal(help.status,0,help.stderr);assert.match(help.stdout,/usage:/);
  for(const args of [["--bin","--wire"],["--wire","safe","--wire","decimal"],["--extension-dir","extensions"],["--help","extra"]]){
    const out=invoke(args);assert.equal(out.status,1);assert.equal(JSON.parse(out.stderr).code,"BAD_ARGS");
  }
  const missing=invoke(["--app-definition","/nonexistent-aip-packaged-definition/app.aip"]);
  assert.equal(missing.status,1);assert.equal(JSON.parse(missing.stderr).code,"APP_MISSING");
  const noDb=invoke([]);assert.equal(noDb.status,1);assert.equal(JSON.parse(noDb.stderr).code,"TEST_DATABASE_REQUIRED");
});
