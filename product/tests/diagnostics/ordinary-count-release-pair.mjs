// Independent paired semantics diagnostic (private synthetic fixture).
// Run with the same isolated PostgreSQL/CLI fixture environment as semantic tests.
import assert from "node:assert/strict";
import { join } from "node:path";
import { after,test } from "node:test";
import { cleanupTemp,root,startFixture } from "../../test-support/service-fixture.mjs";
import { connect } from "../../sdk/index.ts";
after(cleanupTemp);
for(const identity of ["Id","Uuid"])for(const wire of ["decimal","safe"])test("count-only declared release over private rows ("+identity+", "+wire+")",async()=>{
  const definition=`
actor FieldObserver
resource FieldObserver { fields { id: ${identity} } rows read when id = actor }
access publicCount = totalOfVisible(PublicStation)
resource PublicStation {
  fields { id: ${identity}; label: Text(1..30) }
  rows read when true
  aggregate reviewCount: Int {
    source PrivateAssessment
    sourceAccess publicCount
    groupKey station
    callerFilter none
    rowOutput none
    release count
  }
  aggregate publicReviewCount: Int {
    source PrivateAssessment
    sourceAccess publicCount
    groupKey station
    callerFilter none
    rowOutput none
    release count public
  }
  expose read { select id,label,reviewCount,publicReviewCount; sort id; budget { rows 20; depth 1; cost 300; deadline 2s } }
}
resource PrivateAssessment {
  fields { id: ${identity}; reporter: FieldObserver; station: PublicStation }
  rows read when reporter = actor
  expose read { select id,reporter,station; refIds reporter,station; sort id; budget { rows 20; depth 1; cost 300; deadline 2s } }
}
`;
  const id=n=>identity==="Uuid"?"90000000-0000-4000-8000-"+String(n).padStart(12,"0"):n;
  const sql=n=>identity==="Uuid"?"'"+id(n)+"'":String(n);
  const seed="INSERT INTO ${S}.field_observer(id) VALUES("+sql(1)+"),("+sql(2)+"),("+sql(3)+"); INSERT INTO ${S}.public_station(id,label) VALUES("+sql(10)+",'River station'); INSERT INTO ${S}.private_assessment(id,reporter_id,station_id) VALUES("+sql(21)+","+sql(1)+","+sql(10)+"),("+sql(22)+","+sql(2)+","+sql(10)+")";
  const f=await startFixture({definition,seed,wire,actors:{first:id(1),second:id(2),unrelated:id(3)},sdkImport:join(root,"product/sdk/index.ts")});
  try{
    const {contract}=await import(join(f.dir,"binding.ts"));
    const q={read:"PublicStation",select:["id","label","reviewCount","publicReviewCount"]};
    const privateQ={read:"PrivateAssessment",select:["id","reporter","station"]};
    const results=[];
    for(const actor of [null,"first","second","unrelated"]){
      const client=connect(f.base,actor===null?null:f.tokens[actor],contract);
      const rawResponse=await f.post("/read",{query:q},{token:actor??""}); assert.equal(rawResponse.status,200); const raw=rawResponse.body;
      const rows=(await client.read(q)).rows;
      const privateRows=(await client.read(privateQ)).rows; const rawPrivate=await f.post("/read",{query:privateQ},{token:actor??""}); assert.equal(rawPrivate.status,200); assert.deepEqual(privateRows,rawPrivate.body.rows);
      assert.deepEqual(rows,raw.rows);
      assert.equal(privateRows.length,["first","second"].includes(actor)?1:0,"raw access must never broaden");
      results.push({actor:actor??"guest",releasedCount:rows[0].reviewCount,explicitPublicCount:rows[0].publicReviewCount,privateRows:privateRows.length});
    }
    const total=Number(f.sql("SELECT count(*) FROM ${S}.private_assessment"));
    assert.equal(total,2);
    console.log(JSON.stringify({identity,wire,independentStoredTotal:total,results}));
    assert.deepEqual(results.map(row=>row.releasedCount),[0,1,1,0],"default count respects child row visibility");
    assert.deepEqual(results.map(row=>row.explicitPublicCount),[total,total,total,total],"explicit public count releases only the bounded total");
  }finally{await f.stop()}
});
