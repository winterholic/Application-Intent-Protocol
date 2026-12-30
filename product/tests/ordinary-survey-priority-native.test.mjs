// CLEAN-02: independently authored environmental survey priorities.
// Real PostgreSQL, ordinary typed reads, no workers/extensions, both ID wires.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { after, test } from "node:test";
import { cleanupTemp, root, startFixture } from "../test-support/service-fixture.mjs";

const definition = readFileSync(join(root, "product/tests/fixtures/independent-survey-priority/app.aip"), "utf8");
const S = "${S}"; // service fixture substitutes its disposable schema
// Different survey categories, tied scores and tie-breaking day; hidden stations,
// undisclosed verified observations, disclosed unverified observations, and zero counts.
const seed = [
  "INSERT INTO ${S}.surveyor(id) VALUES (1),(2)",
  "INSERT INTO ${S}.survey(id,label,released) VALUES (10,'Wetland',true),(20,'Forest',true),(30,'Embargo',false),(40,'Empty',true)",
  `INSERT INTO ${S}.station(id,survey_id,name,risk,observed_day,published) VALUES
    (101,10,'North bank',90,21,true),(102,10,'South bank',90,20,true),
    (103,10,'Upper pool',90,20,true),(104,10,'Spring',90,14,true),
    (105,10,'Reed bed',70,1,true),(106,10,'Pond',65,5,true),
    (107,10,'Closed site',100,1,false),(201,20,'Birch grove',100,3,true),
    (301,30,'Undisclosed site',100,1,true)`,
  `INSERT INTO ${S}.finding(id,station_id,verified,disclosed) VALUES
    (1,101,true,true),(2,101,true,true),(3,101,true,false),
    (4,102,true,true),(5,102,true,true),(6,103,true,true),(7,103,true,true),
    (8,104,true,true),(9,104,false,true),(10,105,true,true),
    (11,105,true,false),(12,106,false,true),(13,107,true,true),
    (14,201,true,true),(15,301,true,true)`
].join(";")+ ";";
const order = [
  {field:"risk",dir:"desc"},{field:"findings",dir:"desc"},
  {field:"observedDay",dir:"asc"},{field:"id",dir:"asc"},
];
after(cleanupTemp);
for (const wire of ["decimal", "safe"]) test(`independent public survey ordering and exact count (${wire})`, {timeout:120_000}, async () => {
  const f = await startFixture({definition, seed, wire, actors:{reader:1,other:2}});
  try {
    const id = n => wire === "safe" ? n : String(n);
    // Independent SQL oracle, including a deliberately empty survey and a 0-finding station.
    const sqlRows = JSON.parse(f.sql(`SELECT COALESCE(json_agg(json_build_object(
      'id',id,'survey',survey_id,'name',name,'risk',risk,'observedDay',observed_day,'findings',findings)
      ORDER BY risk DESC,findings DESC,observed_day,id),'[]') FROM
      (SELECT s.*, (SELECT COUNT(*) FROM ${S}.finding f WHERE f.station_id=s.id AND f.verified AND f.disclosed) findings
       FROM ${S}.station s JOIN ${S}.survey t ON t.id=s.survey_id WHERE s.published AND t.released) station`))
      .map(r=>({...r,id:id(r.id),survey:id(r.survey)}));
    const counts = JSON.parse(f.sql(`SELECT json_agg(json_build_object('id',t.id,'label',t.label,'stationCount',
      (SELECT COUNT(*) FROM ${S}.station s WHERE s.survey_id=t.id AND s.published)) ORDER BY t.id)
      FROM ${S}.survey t WHERE released`)).map(r=>({...r,id:id(r.id)}));
    assert.deepEqual(sqlRows.map(r=>r.id),[201,102,103,101,104,105,106].map(id));
    assert.deepEqual(sqlRows.map(r=>r.findings),[1,2,2,2,1,1,0]);
    assert.deepEqual(counts.map(r=>r.stationCount),[6,1,0]);
    const read = async (query, token) => {
      const r = await f.post("/read",{query},{token});
      assert.equal(r.body.ok,true,JSON.stringify(r.body));
      return r.body.rows;
    };
    const query={read:"Station",select:["id","survey","name","risk","observedDay","findings"],sort:order,limit:10};
    const survey={read:"Survey",select:["id","label","stationCount"],sort:[{field:"id",dir:"asc"}],limit:10};
    assert.equal(f.fingerprint,f.serviceFingerprint);
    for(const token of ["","reader","other"]){
      assert.deepEqual(await read(query,token),sqlRows);
      assert.deepEqual(await read(survey,token),counts);
      const firstSurvey={...query,filter:[{field:"survey",op:"eq",value:id(10)}]};
      const local=sqlRows.filter(r=>r.survey===id(10));
      for(const offset of [0,2,4,6,30]){
        assert.deepEqual(await read({...firstSurvey,limit:2,offset},token),local.slice(offset,offset+2));
      }
      assert.deepEqual(await read({...query,filter:[{field:"survey",op:"eq",value:id(30)}]},token),[]);
      assert.deepEqual(await read({...query,filter:[{field:"id",op:"eq",value:id(107)}]},token),[]);
      // A caller cannot expand a count release into private source rows.
      const denied=await f.post("/read",{query:{read:"Finding",select:["id"],limit:1}},{token});
      assert.equal(denied.body.ok,false,JSON.stringify(denied.body));
      const oversized=await f.post("/read",{query:{...query,limit:11}},{token});
      assert.equal(oversized.body.ok,false,JSON.stringify(oversized.body));
    }
    // Native persistent recomputation: hide one finding and station, then verify
    // both count and page position change, with no app-side counter update.
    f.sql("UPDATE ${S}.finding SET disclosed=false WHERE id=4; UPDATE ${S}.station SET published=false WHERE id=104");
    await f.restart();
    const revised = sqlRows.filter(r=>r.id!==id(104)).map(r=>r.id===id(102)?{...r,findings:1}:r)
      .sort((a,b)=>b.risk-a.risk||b.findings-a.findings||a.observedDay-b.observedDay||Number(a.id)-Number(b.id));
    assert.deepEqual(await read(query,""),revised);
    assert.deepEqual(await read(survey,""),counts.map(r=>r.id===id(10)?{...r,stationCount:5}:r));
  } finally { await f.stop(); }
});
