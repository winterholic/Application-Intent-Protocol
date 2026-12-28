import assert from "node:assert/strict";
import { test } from "node:test";
import { readFileSync, mkdirSync, writeFileSync, copyFileSync } from "node:fs";
import { join } from "node:path";
import { randomUUID } from "node:crypto";
import { pathToFileURL } from "node:url";
import { startFixture, cleanupTemp, root, run, tsc, psql } from "../test-support/service-fixture.mjs";

test("independent survey zones retain district membership while relabeling", {timeout:180000}, async (t) => {
  const surveyor = randomUUID(), colleague = randomUUID(), district = randomUUID(), zone = randomUUID();
  const definition = readFileSync(join(root,"product/tests/fixtures/survey-zones/zones.aip"),"utf8");
  const importSchema = `aip_sem_import_${randomUUID().replaceAll("-", "").slice(0, 20)}`;
  t.after(() => psql(`DROP SCHEMA IF EXISTS ${importSchema} CASCADE`));
  const fixture = await startFixture({
    definition, actors: { surveyor, colleague },
    seed: `
CREATE SCHEMA ${importSchema};
CREATE TABLE ${importSchema}.survey_import(id uuid PRIMARY KEY, district_id uuid NOT NULL, imported_label text NOT NULL, rank integer NOT NULL);
INSERT INTO ${importSchema}.survey_import VALUES ('${zone}','${district}','Survey quadrant 4',2);
INSERT INTO \${S}.surveyor(id) VALUES ('${surveyor}'),('${colleague}');
INSERT INTO \${S}.district(id,label) VALUES ('${district}','North valley');
INSERT INTO \${S}.survey_zone(id,owner_id,district_id,display_name,priority,closed)
SELECT id,'${surveyor}',district_id,imported_label,rank,false FROM ${importSchema}.survey_import;
`,
  });
  t.after(async()=>{await fixture.stop();cleanupTemp();});
  const consumer = join(fixture.dir,"consumer"), sdk = join(fixture.dir,"sdk");
  mkdirSync(consumer);
  writeFileSync(join(consumer,"package.json"),'{"private":true,"type":"module"}');
  run(process.execPath,["product/tools/build-sdk.mjs","--out",sdk]);
  const pack = JSON.parse(run("npm",["pack","--offline","--json"],{cwd:sdk}))[0].filename;
  run("npm",["install","--offline","--ignore-scripts","--no-audit","--no-fund",join(sdk,pack)],{cwd:consumer});
  const binding = join(consumer,"binding.ts");
  copyFileSync(join(fixture.dir,"binding.ts"),binding);
  writeFileSync(join(consumer,"types.ts"),`
import { connect } from "@aip/sdk";
import { contract } from "./binding.ts";
const client = connect("http://localhost:1", null, contract);
client.apply({apply:"SurveyZone.relabel",target:{ids:["${zone}"]},values:{displayName:"Hill station",priority:8}});
// @ts-expect-error a label edit cannot patch the district reference
client.apply({apply:"SurveyZone.relabel",target:{ids:["${zone}"]},values:{district:"${district}"}});
// @ts-expect-error owner is not part of the label edit request contract
client.apply({apply:"SurveyZone.relabel",target:{ids:["${zone}"]},values:{owner:"${surveyor}"}});
`);
  run(process.env.AIP_TSC ?? tsc,["--strict","--noEmit","--module","nodenext","--moduleResolution","nodenext","--target","esnext","--allowImportingTsExtensions","--skipLibCheck","types.ts"],{cwd:consumer});
  const { connect } = await import(pathToFileURL(join(consumer,"node_modules/@aip/sdk/product/sdk/index.js")).href);
  const { contract } = await import(pathToFileURL(binding).href);
  assert.match(fixture.fingerprint,/^[a-f0-9]{64}$/);
  assert.equal(contract.fingerprint,fixture.fingerprint);
  const owner = connect(fixture.base,fixture.tokens.surveyor,contract);
  const other = connect(fixture.base,fixture.tokens.colleague,contract);
  const query = {read:"SurveyZone",select:["id","owner","district","displayName","priority","closed"],filter:[{field:"id",op:"eq",value:zone}],limit:10};
  const before = (await owner.read(query)).rows;
  assert.equal(before.length,1);
  assert.equal(before[0].district,district);
  assert.equal(before[0].displayName,"Survey quadrant 4");
  assert.equal(before[0].owner,surveyor);
  assert.equal(before[0].priority,2);
  assert.equal(before[0].closed,false);
  const sourceRow = () => fixture.sql(`SELECT id||'|'||district_id||'|'||imported_label||'|'||rank FROM ${importSchema}.survey_import WHERE id='${zone}'`);
  const imported = sourceRow();
  assert.equal(imported,`${zone}|${district}|Survey quadrant 4|2`);
  assert.equal((await other.read(query)).rows.length,0);
  const edited = await owner.apply({apply:"SurveyZone.relabel",target:{ids:[zone]},values:{displayName:"Hill station",priority:8}},{key:"survey-relabel"});
  assert.equal(edited.ok,true,JSON.stringify(edited));
  assert.deepEqual(edited.changed,[zone],"one imported record was relabeled");
  const after = (await owner.read(query)).rows[0];
  assert.equal(after.district,district);
  assert.equal(after.owner,surveyor);
  assert.equal(after.displayName,"Hill station");
  assert.equal(after.priority,8);
  assert.equal(after.closed,false);
  const freshOwner = connect(fixture.base,fixture.tokens.surveyor,contract);
  assert.deepEqual((await freshOwner.read(query)).rows,[after],"fresh SDK reads the persisted relabel");
  assert.equal(fixture.sql(`SELECT display_name||'|'||priority FROM \${S}.survey_zone WHERE id='${zone}'`),"Hill station|8");
  assert.equal(sourceRow(),imported,"original source record is unchanged");
  const denied = await other.apply({apply:"SurveyZone.relabel",target:{ids:[zone]},values:{displayName:"Other station",priority:1}},{key:"nonowner-edit"});
  assert.equal(denied.ok,false);
  assert.equal(denied.code,"WIRE.MISSING_TARGET");
  assert.equal(fixture.sql(`SELECT display_name||'|'||priority FROM \${S}.survey_zone WHERE id='${zone}'`),"Hill station|8");
  assert.deepEqual((await connect(fixture.base,fixture.tokens.surveyor,contract).read(query)).rows,[after]);
  assert.equal(sourceRow(),imported);
});
