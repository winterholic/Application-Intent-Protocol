import assert from "node:assert/strict";
import { test } from "node:test";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { npmDistTag, npmTarballName, protocolMajor, pythonVersion, releaseConfig, sdkPackageManifest, wheelFileName } from "../tools/version.mjs";

const valid = {npmPackage:"@aip/sdk",pypiDistribution:"aip-sdk",pythonImport:"aip_sdk",repository:"https://github.com/example/aip",namesApprovedByOwner:true};
test("release metadata rejects coercion and unsafe repository paths without leaking input", t => {
  const root = mkdtempSync(join(tmpdir(),"aip-release-input-"));
  t.after(()=>rmSync(root,{recursive:true,force:true}));
  mkdirSync(join(root,"product"));
  const path = join(root,"product/release.config.json");
  for (const [key,value] of [["npmPackage",["valid"]],["pypiDistribution",123],["pythonImport",true],["repository","https://github.com/example/aip?token=PRIVATE_VALUE"],["repository","https://github.com/example/.."]]) {
    writeFileSync(path,JSON.stringify({...valid,[key]:value}));
    assert.throws(()=>releaseConfig({},root),error=>!error.message.includes("PRIVATE_VALUE"));
  }
  writeFileSync(path,JSON.stringify(valid));
  assert.equal(releaseConfig({},root).namesApprovedByOwner,true);
  assert.throws(()=>releaseConfig({AIP_NPM_PACKAGE:"PRIVATE_VALUE INVALID"},root),error=>!error.message.includes("PRIVATE_VALUE"));
  writeFileSync(path,"PRIVATE_VALUE invalid JSON");
  assert.throws(()=>releaseConfig({},root),error=>!error.message.includes("PRIVATE_VALUE"));
});
test("artifact naming and protocol metadata reject invalid explicit arguments", () => {
  assert.equal(npmTarballName("@aip/sdk","1.0.0-rc.1"),"aip-sdk-1.0.0-rc.1.tgz");
  assert.equal(wheelFileName("aip-sdk","1.0.0"),"aip_sdk-1.0.0-py3-none-any.whl");
  assert.equal(pythonVersion("1.0.0-rc.1"),"1.0.0rc1");
  assert.equal(npmDistTag("1.0.0"),"latest");
  assert.equal(npmDistTag("1.0.0-rc.1"),"next");
  assert.throws(()=>npmTarballName("../escape","1.0.0"));
  assert.throws(()=>wheelFileName("../escape","1.0.0"));
  assert.throws(()=>npmDistTag("unknown"));
  assert.throws(()=>protocolMajor("aip-protocol/9007199254740993.0"));
  assert.throws(()=>sdkPackageManifest({...valid,repository:"https://github.com/example/aip#fragment"},"1.0.0","aip-protocol/1.0"));
  assert.equal(sdkPackageManifest(valid,"1.0.0","aip-protocol/1.0").name,"@aip/sdk");
});
test("version CLI dispatch only accepts declared commands", () => {
  const path = fileURLToPath(new URL("../tools/version.mjs",import.meta.url));
  for (const arg of ["constructor","toString","__proto__"]) {
    const child = spawnSync(process.execPath,[path,arg],{encoding:"utf8"});
    assert.equal(child.status,2);
    assert.match(child.stderr,/usage:/);
  }
});
