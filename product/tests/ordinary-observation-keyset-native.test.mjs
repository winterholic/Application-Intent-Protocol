// DATA-02/07: independent observatory assignment log, mixed nullable scalar
// and visible relation keysets across actual CLI + both generated SDKs.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { after, test } from "node:test";
import { cleanupTemp, root, startFixture } from "../test-support/service-fixture.mjs";
import { pythonRun, sdkEntry, tsClient } from "./final-support.mjs";

const definition = readFileSync(join(root,"product/tests/fixtures/ordinary-observation-keyset/app.aip"),"utf8");
const S = "${S}";
const seed = [
  "INSERT INTO ${S}.observer(id) VALUES (1),(2)",
  "INSERT INTO ${S}.instrument(id,observer_id,priority,label) VALUES (10,1,2,'North dish'),(11,1,1,'South dish'),(12,2,99,'Private dish'),(13,2,1,'West dish')",
  `INSERT INTO ${S}.observation(id,instrument_id,sequence,confidence,observation_day,visible) VALUES
    (101,10,4,12.30,'2026-12-19',true),(102,10,4,12.30,'2026-12-19',true),
    (103,11,3,12.30,NULL,true),(104,NULL,2,NULL,'2026-12-18',true),
    (105,12,2,NULL,'2026-12-18',true),(106,13,1,-0.15,'2026-12-18',true),
    (107,11,1,0.00,NULL,true),(108,10,3,NULL,NULL,true),(109,NULL,2,0.00,NULL,true),
    (110,12,4,0.00,NULL,true),(111,13,5,999999.99,'2026-12-20',false)`,
].join(";")+";";
const fields=["confidence","observationDay","instrument.priority"];
const sqlFields={sequence:"o.sequence",confidence:"o.confidence",observationDay:"o.observation_day","instrument.priority":"i.priority",id:"o.id"};
const select=["id","sequence","confidence","observationDay",{instrument:{select:["priority","label"]}}];
const directions=["asc","desc"];
after(cleanupTemp);
for (const wire of ["decimal","safe"]) test(`ordinary nullable observation keyset across actual SDKs (${wire})`, {timeout:120000}, async()=>{
  const f=await startFixture({definition,seed,wire,actors:{reader:1,other:2},sdkImport:sdkEntry});
  try{
    const id=n=>wire==="safe"?n:String(n);
    const query={read:"Observation",select};
    const boundary=(row,sort)=>Object.fromEntries([["id",row.id],...sort.filter(s=>s.field!=="id").map(({field})=>[field,field==="instrument.priority"?(row.instrument?.priority??null):row[field]])]);
    const read=async(q,token)=>{
      const r=await f.post("/read",{query:q},{token});
      assert.equal(r.body.ok,true,JSON.stringify(r.body));
      return r.body.rows;
    };
    const oracle=(actor,sort,onlyMissing=false)=>{
      const order=sort.some(s=>s.field==="id")?sort:[...sort,{field:"id",dir:"asc"}];
      const sqlOrder=order.map(({field,dir})=>sqlFields[field]+" "+(dir==="desc"?"DESC":"ASC")).join(",");
      return JSON.parse(f.sql(`SELECT COALESCE(json_agg(row ORDER BY ${order.map(({field,dir})=>'"'+field+'" '+(dir==="desc"?"DESC":"ASC")).join(",")}), '[]')
        FROM (SELECT json_build_object('id',o.id,'sequence',o.sequence,'confidence',o.confidence::text,'observationDay',o.observation_day,
            'instrument',CASE WHEN i.id IS NULL THEN NULL ELSE json_build_object('priority',i.priority,'label',i.label) END) row,
            o.id id,o.sequence sequence,o.confidence confidence,o.observation_day "observationDay",i.priority "instrument.priority"
          FROM ${"${S}"}.observation o LEFT JOIN ${"${S}"}.instrument i
            ON i.id=o.instrument_id AND i.observer_id=${actor} WHERE o.visible ${onlyMissing?"AND i.priority IS NULL":""}
          ORDER BY ${sqlOrder}) q`)).map(row=>({...row,id:id(row.id)}));
    };
    const cases=[];
    for(const a of directions)for(const b of directions)for(const c of directions)
      cases.push(fields.map((field,index)=>({field,dir:[a,b,c][index]})));
    cases.push([{field:"sequence",dir:"desc"},{field:"confidence",dir:"asc"}],[{field:"instrument.priority",dir:"desc"},{field:"id",dir:"desc"}],[{field:"id",dir:"desc"}],[]);
    for(const [token,actor] of [["reader",1],["other",2]]){
      const ts=await tsClient(f,token);
      const pyCases=[];
      for(const sort of cases){
        const expected=oracle(actor,sort);
        assert.equal(expected.length,10);
        assert.deepEqual(await read({...query,sort,limit:20},token),expected);
        for(const limit of [1,3,7]){
          let q={...query,sort,limit};
          let actual=[];
          for(let remaining=expected.length+2;remaining>0;remaining--){
            const rows=(await ts.read(q)).rows;
            if(!rows.length)break;
            actual.push(...rows);
            q={...q,after:boundary(rows.at(-1),sort)};
          }
          assert.deepEqual(actual,expected,`TS page walk ${JSON.stringify({token,sort,limit})}`);
        }
        pyCases.push({sort,expected});
      }
      // Python generated helper, not merely untyped client.read, validates every page.
      const py=pythonRun(f,`
for case in json.loads(os.environ["CASES"]):
    query={**json.loads(os.environ["QUERY"]), "sort":case["sort"], "limit":3}
    observed=[]
    for _ in range(len(case["expected"])+2):
        rows=binding.read_observation(client,query)
        if not rows:
            break
        observed.extend(rows)
        last=rows[-1]
        cursor={"id":last["id"]}
        for sort in case["sort"]:
            field=sort["field"]
            if field!="id": cursor[field]=(last["instrument"] or {}).get("priority") if field=="instrument.priority" else last[field]
        query["after"]=cursor
    assert observed==case["expected"], repr((case, observed))
print(json.dumps(len(json.loads(os.environ["CASES"]))))
`,{token,env:{CASES:JSON.stringify(pyCases),QUERY:JSON.stringify(query)}});
      assert.equal(py,cases.length);
      const sort=cases[0], missing=oracle(actor,sort,true);
      assert.deepEqual(await read({...query,sort,filter:[{field:"instrument.priority",op:"isNull",value:true}]},token),missing);
      const first=oracle(actor,sort)[0], after=boundary(first,sort);
      const sequenceSort=[{field:"sequence"}];
      const sequenceRow=oracle(actor,sequenceSort)[0];
      const invalidSequence={...query,sort:sequenceSort,after:{id:sequenceRow.id,sequence:null}};
      const refused=await f.post("/read",{query:invalidSequence},{token});
      assert.equal(refused.body.ok,false,JSON.stringify(refused.body));
      assert.equal(refused.body.code,"WIRE.BAD_VALUE",JSON.stringify(refused.body));
      for(const [patch,code] of [
        [{after:{id:first.id}},"WIRE.BAD_CURSOR"],
        [{after:{...after,extra:1}},"WIRE.BAD_CURSOR"],
        [{after,offset:1},"WIRE.CURSOR_WITH_OFFSET"],
        [{after:{...after,confidence:12.30}},"WIRE.BAD_VALUE"],
      ]){
        const r=await f.post("/read",{query:{...query,sort,...patch}},{token});
        assert.equal(r.body.ok,false,JSON.stringify(r.body));
        assert.equal(r.body.code,code,JSON.stringify(r.body));
      }
    }
    // Restart with no writes: retained boundary remains valid in the new process.
    const sort=cases[5], rows=oracle(1,sort);
    await f.restart();
    assert.deepEqual(await read({...query,sort,after:boundary(rows[2],sort)}, "reader"),rows.slice(3));
  }finally{await f.stop()}
});
