// Independently authored physical material register, explicit manual native
// selector until the actual current managed PG proof and crosswalk are reviewed.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {readFileSync} from "node:fs";
import {join} from "node:path";
import {pathToFileURL} from "node:url";
import {binary,cleanupTemp,run,startFixture} from "../../test-support/service-fixture.mjs";
import {pythonRun,sdkEntry,tsClient} from "../final-support.mjs";

const definition=readFileSync(new URL("../fixtures/ordinary-material-reconciliation/app.aip",import.meta.url),"utf8");
// Separate deterministic page cohort: ties across five timestamps require an
// actual secondary identity order. Primary reconciliation rows are inserted by
// the real SDK and have independently chosen high/low signed mass adjustments.
const seed=`
INSERT INTO \${S}.technician(id) VALUES(1);
INSERT INTO \${S}.material_batch(id,label) VALUES(1,'reconciliation lot'),(2,'reference lot');
INSERT INTO \${S}.weighing(batch_id,observed,delta,note,revision)
 SELECT 2,'2027-01-01T08:00:00Z'::timestamptz + ((n-1)/5)*interval '1 minute',
 ((n%7)-3)::numeric/100,'reference-'||n,0 FROM generate_series(1,25) AS n ORDER BY n;
`;
const measurements=[
 {observed:"2027-01-01T09:00:00Z",delta:"12345678901234567890.12",note:"gross received"},
 {observed:"2027-01-01T09:00:00Z",delta:"-12345678901234567889.97",note:"tare removed"},
 {observed:"2027-01-01T09:01:00Z",delta:"-0.07",note:"sample consumed"},
 {observed:"2027-01-01T09:02:00Z",delta:"0.00",note:"recheck"},
];
const initialBalances=["12345678901234567890.12","0.15","0.08","0.08"];
after(cleanupTemp);

for(const wire of ["decimal","safe"])test("ordinary material reconciliation: signed exact mass, version correction and full reference pages ("+wire+")",{timeout:120000},async()=>{
 const f=await startFixture({definition,seed,wire,actors:{technician:1},sdkImport:sdkEntry});
 try{
  const id=n=>wire==="safe"?n:String(n);
  const idKind=wire==="safe"?"number":"string";
  const canonicalId=value=>{assert.equal(typeof value,idKind);return String(value);};
  const client=await tsClient(f,"technician");
  const gen=(lang,flag,out,binding)=>run(binary,["service","gen",f.appPath,"--wire",wire,"--lang",lang,flag,"--binding-import",binding,"--out",join(f.dir,out)]);
  gen("ts","--write-requests","write.ts","./binding.ts");
  gen("python","--write-requests","write_requests.py","binding");
  gen("python","--window-requests","window_requests.py","binding");
  const {createOrdinary}=await import(pathToFileURL(join(f.dir,"write.ts")).href);
  const request=(m)=>({create:"Weighing",values:{batch:id(1),revision:0,...m}});
  const raw=async(request,key)=>(await f.post("/apply",{request,key},{token:"technician"})).body;
  const firstIds=[];
  for(let i=0;i<3;i++){
   const result=await createOrdinary(client,request(measurements[i]),{key:"weigh-"+i});
   assert.equal(result.ok,true,JSON.stringify(result));assert.equal(result.created.length,1);
   firstIds.push(result.created[0].id);canonicalId(firstIds.at(-1));
  }
  const py=pythonRun(f,`
import write_requests
r=json.loads(os.environ["WEIGHING"])
receipt=write_requests.create_ordinary(client,r,key="weigh-3")
assert receipt["ok"] and len(receipt["created"])==1
print(json.dumps({"id":receipt["created"][0]["id"]}))
`,{token:"technician",env:{WEIGHING:JSON.stringify(request(measurements[3]))}});
  canonicalId(py.id);firstIds.push(py.id);
  assert.equal(new Set(firstIds.map(String)).size,4);
  const physical=()=>JSON.parse(f.sql(`SELECT COALESCE(json_agg(json_build_array(id::text,delta::text,note,revision) ORDER BY observed,id),'[]') FROM \${S}.weighing WHERE batch_id=1`));
  const initial=measurements.map((m,i)=>[String(firstIds[i]),m.delta,m.note,0]);
  assert.deepEqual(physical(),initial);
  const replay=await createOrdinary(client,request(measurements[0]),{key:"weigh-0"});
  assert.equal(replay.ok,true);assert.equal(replay.replayed,true);assert.equal(replay.created[0].id,firstIds[0]);
  assert.deepEqual(physical(),initial);
  for(const [i,bad] of ["NaN","1e4",1.25,"Infinity"," 7","1.001","100000000000000000000.00"].entries()){
   const badResult=await raw({atomic:[request({...measurements[0],delta:bad,note:"inadmissible"})]},"bad-mass-"+i);
   assert.equal(badResult.ok,false,JSON.stringify(badResult));assert.equal(badResult.code,"WIRE.BAD_VALUE",JSON.stringify(badResult));
   assert.deepEqual(physical(),initial);
  }
  const windowOracle=()=>JSON.parse(f.sql(`SELECT json_agg(json_build_array(id::text,delta::text,running::text,revision) ORDER BY observed,id) FROM (SELECT id,observed,delta,revision,sum(delta) OVER (ORDER BY observed,id ROWS UNBOUNDED PRECEDING)::numeric(38,2) running FROM \${S}.weighing WHERE batch_id=1) q`));
  const windowOptions={window:["runningMass"],select:["id","batch","delta","revision"],partition:{batch:id(1)}};
  const windowSnapshot=async c=>{
   const values=(await c.window("Weighing",windowOptions)).rows.map(r=>{
    assert.equal(canonicalId(r.batch),"1");assert.equal(typeof r.delta,"string");assert.equal(typeof r.runningMass,"string");
    return [canonicalId(r.id),r.delta,r.runningMass,r.revision];
   });
   assert.deepEqual(values,windowOracle());
   return values;
  };
  const net=async c=>{
   const values=(await c.read({read:"MaterialBatch",select:["id","label","netMass"],sort:[{field:"id"}]})).rows;
   const oracle=JSON.parse(f.sql(`SELECT json_agg(json_build_array(id::text,total) ORDER BY id) FROM (SELECT b.id,COALESCE(sum(w.delta),0)::numeric(28,2)::text total FROM \${S}.material_batch b LEFT JOIN \${S}.weighing w ON w.batch_id=b.id GROUP BY b.id) q`));
   const observed=values.map(r=>[canonicalId(r.id),r.netMass]);assert.deepEqual(observed,oracle);
   return observed[0][1];
  };
  assert.deepEqual((await windowSnapshot(client)).map(r=>r[2]),initialBalances);
  assert.equal(await net(client),"0.08");

  // Two editors read revision 0. Only the first correction advances it;
  // the stale edit cannot silently overwrite the stored sample.
  const correction=(revision,delta,note)=>({apply:"Weighing.correct",target:{ids:[firstIds[2]]},expect:{revision},values:{delta,note}});
  const missing={...correction(0,"-0.02","missing version")};delete missing.expect;
  const absent=await raw(missing,"missing-revision");
  assert.equal(absent.ok,false);assert.equal(absent.code,"WIRE.BAD_REQUEST",JSON.stringify(absent));
  const incomplete=await raw({...correction(0,"-0.02","empty version"),expect:{}},"empty-revision");
  assert.equal(incomplete.ok,false);assert.equal(incomplete.code,"WIRE.BAD_VALUE",JSON.stringify(incomplete));
  assert.deepEqual(physical(),initial);
  const approved=correction(0,"-0.02","corrected sample");
  const edit=await client.apply(approved,{key:"correct-1"});
  assert.equal(edit.ok,true,JSON.stringify(edit));
  const corrected=initial.map(x=>x.slice());corrected[2]=[String(firstIds[2]),"-0.02","corrected sample",1];
  assert.deepEqual(physical(),corrected);
  const stale=await raw(correction(0,"-0.03","stale correction"),"stale-revision");
  assert.equal(stale.ok,false);assert.equal(stale.code,"WIRE.CONFLICT",JSON.stringify(stale));
  assert.deepEqual(physical(),corrected);
  assert.equal(await net(client),"0.13");
  const second=await client.apply(correction(1,"-0.04","confirmed sample"),{key:"correct-2"});
  assert.equal(second.ok,true,JSON.stringify(second));
  corrected[2]=[String(firstIds[2]),"-0.04","confirmed sample",2];
  assert.deepEqual(physical(),corrected);
  assert.equal(await net(client),"0.11");
  const finalWindow=await windowSnapshot(client);
  assert.deepEqual(finalWindow.map(r=>r[2]),["12345678901234567890.12","0.15","0.11","0.11"]);

  // Actual complete keyset walk in both directions with tied Time values.
  const pageQuery={read:"Weighing",select:["id","observed","delta","note"],filter:[{field:"batch",op:"eq",value:id(2)}],limit:20};
  const walks=[];
  for(const dir of ["asc","desc"]){
   const sort=[{field:"observed",dir},{field:"id",dir}];
   const expected=JSON.parse(f.sql(`SELECT json_agg(json_build_array(id::text,delta::text,note) ORDER BY observed ${dir},id ${dir}) FROM \${S}.weighing WHERE batch_id=2`));
   const seen=[];let query={...pageQuery,sort};
   for(const count of [20,5,0]){
    const rows=(await client.read(query)).rows;assert.equal(rows.length,count);
    seen.push(...rows.map(r=>[canonicalId(r.id),r.delta,r.note]));
    if(rows.length){const last=rows.at(-1);query={...pageQuery,sort,after:{observed:last.observed,id:last.id}};}
   }
   assert.deepEqual(seen,expected);assert.equal(new Set(seen.map(r=>r[0])).size,25);
   walks.push({query:{...pageQuery,sort},expected});
  }
  await f.restart();
  const fresh=await tsClient(f,"technician");
  const correctedReplay=await fresh.apply(correction(1,"-0.04","confirmed sample"),{key:"correct-2"});
  assert.equal(correctedReplay.ok,true);assert.equal(correctedReplay.replayed,true);
  assert.deepEqual(physical(),corrected);
  assert.deepEqual(await windowSnapshot(fresh),finalWindow);assert.equal(await net(fresh),"0.11");
  const other=pythonRun(f,`
import window_requests
cases=json.loads(os.environ["WALKS"])
for case in cases:
    query=case["query"]
    seen=[]
    for count in (20,5,0):
        rows=binding.read_weighing(client,query)
        assert len(rows)==count
        seen.extend([[str(r["id"]),r["delta"],r["note"]] for r in rows])
        if rows:
            last=rows[-1]
            query={**case["query"],"after":{"observed":last["observed"],"id":last["id"]}}
    assert seen==case["expected"]
batch=1 if binding.ID_WIRE=="safe-number-v13" else "1"
rows=window_requests.window_weighing(client,window=["runningMass"],select=["id","batch","delta","revision"],partition={"batch":batch})
assert [[str(r["id"]),r["delta"],r["runningMass"],r["revision"]] for r in rows]==json.loads(os.environ["WINDOW"])
print(json.dumps({"directions":len(cases),"windowRows":len(rows)}))
`,{token:"technician",env:{WALKS:JSON.stringify(walks),WINDOW:JSON.stringify(finalWindow)}});
  assert.deepEqual(other,{directions:2,windowRows:4});
  console.log(JSON.stringify({wire,registerRows:physical(),runningMass:finalWindow,netMass:"0.11",walks:other,invalidRejected:7,version:2,restartReplay:true}));
 }finally{await f.stop();}
});
