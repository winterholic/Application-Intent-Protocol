// Independent ordered exhibition route register: physical uniqueness, real
// mutable order, atomic edit rollback/deletion and historical receipts.
// Explicit manual native selector; no old application test registration changed.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {createHash} from "node:crypto";
import {readFileSync} from "node:fs";
import {cleanupTemp,startFixture} from "../../test-support/service-fixture.mjs";
import {pythonRun,tsClient,sdkEntry} from "../final-support.mjs";

const definition=readFileSync(new URL("../fixtures/ordinary-exhibition-route-lifecycle/app.aip",import.meta.url),"utf8");
const seed="INSERT INTO ${S}.exhibition_keeper(id) VALUES(1); INSERT INTO ${S}.exhibit_route(id,label) VALUES(1,'restoration gallery'),(2,'outdoor gallery');";
const infrastructure=schema=>"aip_infra_"+createHash("sha256").update(schema).digest("hex").slice(0,52);
after(cleanupTemp);

for(const wire of ["decimal","safe"])test("ordinary ordered exhibit stop lifecycle and durable receipts ("+wire+")",{timeout:120000},async()=>{
  const f=await startFixture({definition,seed,wire,actors:{keeper:1},sdkImport:sdkEntry});
  try {
    const client=await tsClient(f,"keeper");
    const id=n=>wire==="safe"?Number(n):String(n);
    const canonical=x=>{assert.equal(typeof x,wire==="safe"?"number":"string");return String(x);};
    const state=()=>JSON.parse(f.sql("SELECT json_build_object('rows',(SELECT COALESCE(json_agg(json_build_array(id::text,route_id::text,ordinal,label,detail) ORDER BY route_id,ordinal,id),'[]'::json) FROM ${S}.exhibit_stop),'keys',(SELECT COALESCE(json_agg(key ORDER BY key),'[]'::json) FROM ${S}.aip_idem),'audits',(SELECT count(*) FROM "+infrastructure(f.schema)+".aip_audit))"));
    const make=(route,ordinal,label,detail)=>({create:"ExhibitStop",values:{route:id(route),ordinal,label,detail}});
    const revise=(target,values)=>({apply:"ExhibitStop.revise",target:{ids:[target]},values});
    const remove=target=>({apply:"ExhibitStop.remove",target:{ids:[target]}});
    const batch=(operations,key)=>client.bundle({atomic:operations},{key});
    const failed=async(p,before,code)=>{
      const refusal=await p;assert.equal(refusal.ok,false,JSON.stringify(refusal));
      assert.equal(refusal.code,code,JSON.stringify(refusal));assert.deepEqual(state(),before);
    };
    const row=(identity,route,ordinal,label,detail)=>[canonical(identity),String(route),ordinal,label,detail];
    const empty=state();assert.deepEqual(empty,{rows:[],keys:[],audits:0});

    // Two ordinary generated TS creates in one transaction. Creation identity
    // order is deliberately different from exhibition ordinal order.
    const first=await batch([make(1,10,"Paper layers","fiber detail"),make(1,30,"Glass fragment","edge detail")],"route-first");
    assert.equal(first.ok,true,JSON.stringify(first));assert.equal(first.created.length,2);
    const [a,b]=first.created.map(x=>x.id);canonical(a);canonical(b);
    const third=pythonRun(f,`
values=json.loads(os.environ["STOP"])
r=binding.create_exhibit_stop(client,values,key="route-middle")
assert r["ok"] and len(r["created"])==1
print(json.dumps({"id":r["created"][0]["id"]}))
`,{token:"keeper",env:{STOP:JSON.stringify(make(1,20,"Color sample","pigment detail").values)}});
    const c=third.id;canonical(c);
    const rest=await batch([make(1,40,"Metal shell","patina detail"),make(1,50,"Textile sample","thread detail"),make(2,10,"Garden sign","outdoor detail")],"route-rest");
    assert.equal(rest.ok,true,JSON.stringify(rest));assert.equal(rest.created.length,3);
    const [d,e,other]=rest.created.map(x=>x.id);
    for(const x of [d,e,other])canonical(x);
    assert.equal(new Set([a,b,c,d,e,other].map(String)).size,6);
    const original=[
      row(a,1,10,"Paper layers","fiber detail"),
      row(c,1,20,"Color sample","pigment detail"),
      row(b,1,30,"Glass fragment","edge detail"),
      row(d,1,40,"Metal shell","patina detail"),
      row(e,1,50,"Textile sample","thread detail"),
      row(other,2,10,"Garden sign","outdoor detail"),
    ];
    const initial=state();assert.deepEqual(initial.rows,original);
    assert.deepEqual(initial.keys,["route-first","route-middle","route-rest"]);assert.equal(initial.audits,6);
    assert.equal(f.sql("SELECT count(*) FROM pg_index i WHERE i.indrelid='${S}.exhibit_stop'::regclass AND i.indisunique AND NOT i.indisprimary AND (SELECT array_agg(a.attname::text ORDER BY k.n) FROM unnest(i.indkey::smallint[]) WITH ORDINALITY k(attnum,n) JOIN pg_attribute a ON a.attrelid=i.indrelid AND a.attnum=k.attnum)=ARRAY['route_id','ordinal']"),"1");

    // The uniqueness key is scoped to the route, not global. Same ordinal
    // in route two is a valid independent control; two ways to collide in
    // route one are rejected before any new key or audit can settle.
    const future=make(1,20,"Replacement label","clean detail");
    await failed(batch([future],"reuse-position"),initial,"WIRE.ALREADY_EXISTS");
    await failed(client.apply(revise(b,{ordinal:10}),{key:"duplicate-position"}),initial,"WIRE.ALREADY_EXISTS");

    // A late constraint failure must roll back an earlier valid change and
    // no failure receipt may survive. This is not three independent calls.
    await failed(batch([revise(d,{label:"Must roll back"}),revise(e,{ordinal:40})],"rollback-reorder"),initial,"WIRE.ALREADY_EXISTS");
    assert.equal(f.sql("SELECT count(*) FROM ${S}.aip_idem WHERE key IN ('reuse-position','duplicate-position','rollback-reorder')"),"0");

    // Three legal ordered mutations within one atomic bundle implement a
    // swap without transient unique-key collision. Partial text patch on
    // the second mutation leaves omitted detail untouched. Stable IDs
    // remain stable after position changes.
    const swapped=await batch([revise(a,{ordinal:90}),revise(b,{ordinal:10,label:"Glass fragment corrected"}),revise(a,{ordinal:30})],"swap-stops");
    assert.equal(swapped.ok,true,JSON.stringify(swapped));
    assert.deepEqual(swapped.applied.map(x=>x.changed),[[a],[b],[a]]);
    const afterSwap=[
      row(b,1,10,"Glass fragment corrected","edge detail"),
      row(c,1,20,"Color sample","pigment detail"),
      row(a,1,30,"Paper layers","fiber detail"),
      original[3],original[4],original[5],
    ];
    const ordered=state();assert.deepEqual(ordered.rows,afterSwap);
    assert.deepEqual(ordered.keys,[...initial.keys,"swap-stops"].sort());assert.equal(ordered.audits,9);

    // Physical removal makes only that one position available. The exact
    // previously refused create/key can now settle, and the replacement
    // obtains a new identity rather than reviving the removed row.
    const deleted=await client.apply(remove(c),{key:"retire-stop"});
    assert.equal(deleted.ok,true,JSON.stringify(deleted));assert.deepEqual(deleted.changed,[c]);
    const afterDelete=state();assert.deepEqual(afterDelete.rows,afterSwap.filter(x=>x[0]!==String(c)));
    assert.deepEqual(afterDelete.keys,[...ordered.keys,"retire-stop"].sort());assert.equal(afterDelete.audits,10);
    assert.equal(f.sql("SELECT count(*) FROM ${S}.exhibit_stop WHERE id="+String(c)),"0");
    const replacement=await batch([future],"reuse-position");
    assert.equal(replacement.ok,true,JSON.stringify(replacement));assert.equal(replacement.created.length,1);
    const newId=replacement.created[0].id;canonical(newId);
    assert.ok(![a,b,c,d,e,other].map(String).includes(String(newId)));
    const finalExpected=[afterSwap[0],row(newId,1,20,"Replacement label","clean detail"),...afterSwap.slice(2)];
    const final=state();assert.deepEqual(final.rows,finalExpected);
    assert.deepEqual(final.keys,[...afterDelete.keys,"reuse-position"].sort());assert.equal(final.audits,11);

    // After mutation, actual complete keyset walks must follow ordinal then
    // identity in both directions, compare to independent physical SQL, and
    // never include the second route or retired identity.
    const walks=[];
    for(const dir of ["asc","desc"]){
      const expected=JSON.parse(f.sql("SELECT json_agg(json_build_array(id::text,route_id::text,ordinal,label,detail) ORDER BY ordinal "+dir+",id "+dir+") FROM ${S}.exhibit_stop WHERE route_id=1"));
      const base={read:"ExhibitStop",select:["id","route","ordinal","label","detail"],filter:[{field:"route",op:"eq",value:id(1)}],sort:[{field:"ordinal",dir},{field:"id",dir}],limit:2};
      let query=base;const seen=[];
      for(const count of [2,2,1,0]){
        const rows=(await client.read(query)).rows;assert.equal(rows.length,count);
        seen.push(...rows.map(x=>[canonical(x.id),canonical(x.route),x.ordinal,x.label,x.detail]));
        if(rows.length){const last=rows.at(-1);query={...base,after:{ordinal:last.ordinal,id:last.id}};}
      }
      assert.deepEqual(seen,expected);assert.equal(new Set(seen.map(x=>x[0])).size,5);
      assert.ok(seen.every(x=>x[0]!==String(c)&&x[1]==="1"));walks.push({query:base,expected});
    }

    // Restart the real service. A generated Python delete replay of the
    // retired ID must return its old success without reevaluating the
    // now-absent row, or accidentally deleting the replacement at that slot.
    await f.restart();
    const otherSdk=pythonRun(f,`
i=int(os.environ["RETIRED"]) if binding.ID_WIRE=="safe-number-v13" else os.environ["RETIRED"]
r=binding.apply_exhibit_stop_remove(client,{"ids":[i]},key="retire-stop")
assert r["ok"] and r["replayed"] and r["changed"]==[i]
for case in json.loads(os.environ["WALKS"]):
    query=case["query"]
    seen=[]
    for count in (2,2,1,0):
        rows=binding.read_exhibit_stop(client,query)
        assert len(rows)==count
        seen.extend([[str(x["id"]),str(x["route"]),x["ordinal"],x["label"],x["detail"]] for x in rows])
        if rows:
            last=rows[-1]
            query={**case["query"],"after":{"ordinal":last["ordinal"],"id":last["id"]}}
    assert seen==case["expected"]
print(json.dumps({"replayed":r["replayed"],"walks":2}))
`,{token:"keeper",env:{RETIRED:String(c),WALKS:JSON.stringify(walks)}});
    assert.deepEqual(otherSdk,{replayed:true,walks:2});assert.deepEqual(state(),final);
    console.log(JSON.stringify({wire,original:initial.rows,afterSwap:ordered.rows,retired:String(c),replacement:String(newId),final,walks:otherSdk.walks,replay:otherSdk.replayed}));
  }finally{await f.stop();}
});
