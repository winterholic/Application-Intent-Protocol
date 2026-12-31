// Independent neutral fixture identity pairing; synthetic DSNs only. The
// generic low-level guard and retained legacy adapter tests still run.
import assert from "node:assert/strict";
import {test} from "node:test";
import {assertApprovedFixtureDsnPair} from "../test-support/postgres-guard.mjs";

const fixtures=[
  {port:55481,user:"observer",dbname:"aip_test_measurement",adminUser:"maintainer"},
  {port:55482,user:"librarian",dbname:"aip_test_catalog",adminUser:"librarian"},
];
const keyword=(port,db,user)=>`host=127.0.0.1 port=${port} dbname=${db} user=${user}`;
const testA=keyword(55481,"aip_test_measurement","observer");
const adminA=keyword(55481,"postgres","maintainer");
const testB="postgresql://librarian@127.0.0.1:55482/aip_test_catalog";
const adminB="postgresql://librarian@127.0.0.1:55482/postgres";
const guard=(databaseDsn=testA,adminDsn=adminA,aliasDsn=databaseDsn,identities=fixtures)=>assertApprovedFixtureDsnPair({
  databaseDsn,adminDsn,aliasDsn,fixtures:identities,
  aliasName:"AIP_NEUTRAL_FIXTURE_ALIAS",fixtureLabel:"neutral fixture",
});

test("two independently approved fixture roles and literal aliases",()=>{
  assert.deepEqual(guard(),{host:"127.0.0.1",port:55481,user:"observer",dbname:"aip_test_measurement",raw:testA});
  assert.deepEqual(guard(testB,adminB),{host:"127.0.0.1",port:55482,user:"librarian",dbname:"aip_test_catalog",raw:testB});
});
test("no implicit, shared, unapproved or alternate fixture identities",()=>{
  for(const raw of [
    keyword(5432,"aip_test_measurement","observer"),
    keyword(55483,"aip_test_measurement","observer"),
    keyword(55481,"aip_test_other","observer"),
    keyword(55481,"aip_test_measurement","other"),
    "host=localhost port=55481 dbname=aip_test_measurement user=observer",
    "host=db.example.test port=55481 dbname=aip_test_measurement user=observer",
  ]) assert.throws(()=>guard(raw));
  assert.throws(()=>assertApprovedFixtureDsnPair({databaseDsn:undefined,aliasDsn:undefined,adminDsn:adminA,fixtures}),/explicit/);
  assert.throws(()=>guard(testA,adminA,testB),/identical/);
  assert.throws(()=>guard(testA,adminB),/same fixture port/);
  assert.throws(()=>guard(testA,keyword(55481,"postgres","observer")));
  assert.throws(()=>guard(testA,keyword(55481,"aip_test_measurement","observer")),/maintenance database/);
});
test("connection options never reinterpret approved fixture identity",()=>{
  assert.throws(()=>guard(testA+" options='-c application_name=measurement'"),/options must not override/);
  assert.throws(()=>guard(testB+"?OPTIONS=application_name%3Dcatalog",adminB),/options must not override/);
  assert.throws(()=>guard(testA,adminA+" options='-c application_name=maintenance'"),/options must not override/);
});
test("approved identities are mandatory and malformed/duplicate declarations refuse",()=>{
  for(const list of [[],[{...fixtures[0],port:5432}],[{...fixtures[0],dbname:"postgres"}],[fixtures[0],fixtures[0]]]){
    assert.throws(()=>guard(testA,adminA,testA,list));
  }
});
