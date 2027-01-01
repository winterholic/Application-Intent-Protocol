// Ordinary multi-field optimistic comparison with explicit SQL null.
// Test-owned neutral rows; no access-policy change or external dependency.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {createHash} from "node:crypto";
import {join} from "node:path";
import {cleanupTemp,startFixture} from "../../test-support/service-fixture.mjs";
import {pythonRun,sdkEntry,tsClient} from "../final-support.mjs";
const definition=`
resource Reader { fields { id: Id } }
actor Reader
resource Reading {
 fields { id: Id; memo: Text(1..12)?; amount: Decimal(8,2)?; version: Int(0..20) }
 rows read when true
 transition replace { from true; allow true; expect memo,amount; patch memo,amount }
 expose apply replace { target id; bulk maxRows 2 }
 expose read { select id,memo,amount,version; sort id; budget {rows 10;depth 1;deadline 2s;cost 1000} }
}
`;
const seed="INSERT INTO ${S}.reader(id) VALUES(1); INSERT INTO ${S}.reading(id,memo,amount,version) VALUES (1,NULL,NULL,0),(2,'existing',7.50,0),(3,NULL,3.00,0);";
after(cleanupTemp);
for(const wire of ["decimal","safe"])test("ordinary nullable multi-key compare and set "+wire,{timeout:120000},async()=>{
 const f=await startFixture({definition,seed,wire,actors:{reader:1},sdkImport:sdkEntry});
 try{
  const id=n=>wire==="safe"?n:String(n),infra="aip_infra_"+createHash("sha256").update(f.schema).digest("hex").slice(0,52);
  const state=()=>JSON.parse(f.sql("SELECT json_build_object('rows',(SELECT json_agg(json_build_array(id,memo,amount::text,version) ORDER BY id) FROM ${S}.reading),'journal',(SELECT COALESCE(json_agg(key ORDER BY key),'[]'::json) FROM ${S}.aip_idem),'audit',(SELECT count(*) FROM "+infra+".aip_audit))"));
  const initial=state();
  assert.deepEqual(initial,{rows:[[1,null,null,0],[2,"existing","7.50",0],[3,null,"3.00",0]],journal:[],audit:0});
  const client=await tsClient(f,"reader"),binding=await import(join(f.dir,"binding.ts")),{connect}=await import(sdkEntry);
  const extra=await f.addInstance(),peer=connect(extra.base,f.tokens.reader,binding.contract);
  const op=(row,expect,values)=>({apply:"Reading.replace",target:{ids:[id(row)]},expect,values});
  const none={memo:null,amount:null};
  const lhs=op(1,none,{memo:"first",amount:"1.25"}),rhs=op(1,none,{memo:"second",amount:"2.50"});
  const [a,b]=await Promise.all([client.apply(lhs,{key:"race-first"}),peer.apply(rhs,{key:"race-second"})]);
  const good=[a,b].find(x=>x.ok),bad=[a,b].find(x=>!x.ok);
  assert.ok(good,JSON.stringify([a,b]));assert.ok(bad,JSON.stringify([a,b]));assert.equal(bad.code,"WIRE.CONFLICT");
  const winning=a.ok?lhs:rhs,losing=a.ok?rhs:lhs,winnerKey=a.ok?"race-first":"race-second",loserKey=a.ok?"race-second":"race-first";
  assert.deepEqual(good.changed,[id(1)]);
  const afterRace=state(),w=winning.values;
  assert.deepEqual(afterRace,{rows:[[1,w.memo,w.amount,0],...initial.rows.slice(1)],journal:[winnerKey],audit:1});
  const corrected=pythonRun(f,`
req=json.loads(os.environ["REQUEST"])
out=binding.apply_reading_replace(client,req["target"],req["values"],req["expect"],key=os.environ["KEY"])
print(json.dumps(out))
`,{token:"reader",env:{REQUEST:JSON.stringify({...losing,expect:w}),KEY:loserKey}});
  assert.equal(corrected.ok,true,JSON.stringify(corrected));assert.deepEqual(corrected.changed,[id(1)]);
  const current=losing.values,beforeFailure=state();
  assert.deepEqual(beforeFailure.rows[0],[1,current.memo,current.amount,0]);
  const stale=op(2,{memo:"existing",amount:"7.51"},{memo:null,amount:null});
  const valid=op(1,current,none);
  const failed=await client.bundle({atomic:[valid,stale]},{key:"batch"});
  assert.equal(failed.ok,false,JSON.stringify(failed));assert.equal(failed.code,"WIRE.CONFLICT");
  assert.deepEqual(state(),beforeFailure);
  const correctedBatch={atomic:[valid,op(2,{memo:"existing",amount:"7.50"},none)]};
  const batch=await client.bundle(correctedBatch,{key:"batch"});
  assert.equal(batch.ok,true,JSON.stringify(batch));
  const afterBatch=state();
  assert.deepEqual(afterBatch.rows,[[1,null,null,0],[2,null,null,0],[3,null,"3.00",0]]);
  assert.deepEqual(afterBatch.journal,["batch","race-first","race-second"]);assert.equal(afterBatch.audit,4);
  const noop=await client.apply(op(3,{memo:null,amount:"3.00"},{memo:null}),{key:"noop"});
  assert.equal(noop.ok,true,JSON.stringify(noop));assert.deepEqual(noop.changed,[]);assert.deepEqual(noop.unchanged,[id(3)]);
  const afterNoop=state();
  assert.deepEqual(afterNoop.rows,afterBatch.rows);assert.deepEqual(afterNoop.journal,["batch","noop","race-first","race-second"]);
  await extra.stop();await f.restart();
  const py=pythonRun(f,`
q=json.loads(os.environ["REQUEST"])
out=client.bundle(q["atomic"],key="batch")
rows=binding.read_reading(client,{"read":"Reading","select":["id","memo","amount","version"],"sort":[{"field":"id"}]})
print(json.dumps({"out":out,"rows":rows}))
`,{token:"reader",env:{REQUEST:JSON.stringify(correctedBatch)}});
  assert.equal(py.out.ok,true,JSON.stringify(py.out));assert.equal(py.out.replayed,true);assert.deepEqual(py.out.applied,batch.applied);
  assert.deepEqual(py.rows.map(r=>[Number(r.id),r.memo,r.amount,r.version]),afterNoop.rows);
  assert.deepEqual(state(),afterNoop);
  console.log(JSON.stringify({wire,winner:winnerKey,loser:bad.code,rollback:failed.code,noop:noop.unchanged,replayed:py.out.replayed,final:afterNoop}));
 }finally{await f.stop();}
});
