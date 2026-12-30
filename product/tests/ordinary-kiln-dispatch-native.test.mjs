// DATA-06/BIZ-04: workshop dispatch with declarative conditional effects,
// ordinary compose + bundle, linked generated IDs and actual journal recovery.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { after, test } from "node:test";
import { cleanupTemp, root, startFixture } from "../test-support/service-fixture.mjs";
import { pythonRun, sdkEntry, tsClient } from "./final-support.mjs";
import { connect, WriteUnsettled } from "../sdk/index.ts";

const definition = readFileSync(join(root,"product/tests/fixtures/ordinary-kiln-dispatch/app.aip"),"utf8");
const seed = [
  "INSERT INTO ${S}.potter(id) VALUES (1),(2)",
  "INSERT INTO ${S}.clay_bin(id,owner_id,remaining) VALUES (10,1,10),(20,2,7)",
  "INSERT INTO ${S}.piece(id,owner_id,room,label,state,glaze,clay_units) VALUES (101,1,1,'Bowl','wet',true,5),(102,1,1,'Tile','wet',false,3),(103,1,2,'Cup','wet',true,4),(104,1,1,'Vase','wet',true,2),(201,2,1,'Other','wet',true,6)",
  "INSERT INTO ${S}.kiln_meter(id,piece_id,points) VALUES (1,101,10),(2,103,20),(3,104,99),(4,201,12)"
].join(";")+";";
after(cleanupTemp);
for(const wire of ["decimal","safe"]) test(`ordinary independent kiln dispatch atomic receipts (${wire})`,{timeout:120000},async()=>{
  const f=await startFixture({definition,seed,wire,actors:{maker:1,other:2},sdkImport:sdkEntry});
  try{
    const id=n=>wire==="safe"?n:String(n);
    const debit=(n,bin=10)=>({apply:"ClayBin.reserve",target:{ids:[id(bin)]},input:{amount:n}});
    const compose=(targets)=>({compose:"Piece",targets:{ids:targets.map(id)},steps:[{transition:"prepare"},{create:"KilnCard",values:{owner:{item:"owner"},label:{item:"label"},units:{item:"clayUnits"}}}]});
    const request=(targets=[101,102],last=1)=>({atomic:[
      debit(2),compose(targets),debit(1),
      {create:"Firing",values:{owner:id(1),title:"Morning kiln",state:"planned"}},
      {create:"FiringNote",values:{owner:id(1),memo:"Inspect glaze before unloading"},refs:{firing:{created:3}}},
      {apply:"Firing.queue",target:{created:3}},
      debit(last),
    ]});
    const db=()=>JSON.parse(f.sql(`SELECT json_build_object(
      'bins',(SELECT json_agg(json_build_array(id,remaining) ORDER BY id) FROM ${"${S}"}.clay_bin),
      'pieces',(SELECT json_agg(json_build_array(id,state,clay_units) ORDER BY id) FROM ${"${S}"}.piece),
      'meters',(SELECT json_agg(json_build_array(id,points) ORDER BY id) FROM ${"${S}"}.kiln_meter),
      'cards',(SELECT COALESCE(json_agg(json_build_array(id,label,units) ORDER BY id),'[]') FROM ${"${S}"}.kiln_card),
      'firings',(SELECT COALESCE(json_agg(json_build_array(id,title,state) ORDER BY id),'[]') FROM ${"${S}"}.firing),
      'notes',(SELECT COALESCE(json_agg(json_build_array(id,firing_id,memo) ORDER BY id),'[]') FROM ${"${S}"}.firing_note),
      'journal',(SELECT COALESCE(json_agg(key ORDER BY key),'[]') FROM ${"${S}"}.aip_idem),
      'outbox',(SELECT count(*) FROM ${"${S}"}.aip_outbox))`));
    const initial=db();
    assert.deepEqual(initial.bins,[[10,10],[20,7]]);
    assert.deepEqual(initial.meters,[[1,10],[2,20],[3,99],[4,12]]);
    assert.deepEqual(initial.cards,[]);
    assert.equal(f.fingerprint,f.serviceFingerprint);
    const ts=await tsClient(f,"maker");
    const fail=async(req,key,code)=>{
      const r=await ts.bundle(req,{key});
      assert.equal(r.ok,false,JSON.stringify(r));
      assert.equal(r.code,code,JSON.stringify(r));
      assert.deepEqual(db(),initial,"whole business+journal+outbox rollback");
    };
    await fail(request([101,102],99),"repairable-dispatch","WIRE.INVALID_STATE");
    // Failure in compose after an earlier reserve, including actual side-effect arithmetic overflow.
    await fail(request([101,104]),"meter-overflow","WIRE.BAD_VALUE");
    // All rows individually visible but different declared scopes.
    await fail(request([101,103]),"mixed-room","WIRE.NOT_SAME_SCOPE");
    await fail(request([101,201]),"foreign-target","WIRE.MISSING_TARGET");
    assert.deepEqual(db(),initial);
    // Existing global operation budget and prior-create reference contract,
    // checked at actual HTTP ingress, not just the static SDK surface.
    const tooMany=await f.post("/apply",{request:{atomic:Array.from({length:21},()=>debit(1))},key:"too-many"},{token:"maker"});
    assert.equal(tooMany.body.ok,false);assert.equal(tooMany.body.code,"WIRE.BULK_LIMIT");
    const badRef=request();badRef.atomic[5].target={created:1};
    const badReference=await f.post("/apply",{request:badRef,key:"compose-created-reference"},{token:"maker"});
    assert.equal(badReference.body.ok,false);assert.equal(badReference.body.code,"WIRE.VALUE_SOURCE_NOT_ALLOWED");
    assert.deepEqual(db(),initial);

    const intended=request();
    const written=await ts.bundle(intended,{key:"repairable-dispatch"});
    assert.equal(written.ok,true,JSON.stringify(written));
    assert.deepEqual(written.ops,[
      {kind:"apply",applied:[0,1],created:[0,0]},
      {kind:"compose",applied:[1,2],created:[0,2]},
      {kind:"apply",applied:[2,3],created:[2,2]},
      {kind:"create",applied:[3,3],created:[2,3]},
      {kind:"create",applied:[3,3],created:[3,4]},
      {kind:"apply",applied:[3,4],created:[4,4]},
      {kind:"apply",applied:[4,5],created:[4,4]},
    ]);
    assert.deepEqual(written.created.map(r=>r.resource),["KilnCard","KilnCard","Firing","FiringNote"]);
    // created reference 3 names request op #3, not flattened created receipt #3.
    const [card1,card2,firing,note]=written.created.map(r=>r.id);
    assert.deepEqual(written.applied.map(r=>r.changed),[[id(10)],[id(101),id(102)],[id(10)],[firing],[id(10)]]);
    assert.deepEqual(written.applied.map(r=>r.unchanged),[[],[],[],[],[]]);
    assert.deepEqual(written.tags,["ClayBin","Firing","FiringNote","KilnCard","KilnMeter","Piece"]);
    const stored=db();
    assert.deepEqual(stored.bins,[[10,6],[20,7]]);
    assert.deepEqual(stored.pieces,[[101,"ready",1],[102,"ready",1],[103,"wet",4],[104,"wet",2],[201,"wet",6]]);
    assert.deepEqual(stored.meters,[[1,15],[2,20],[3,99],[4,12]],"effect uses pre-transition 5; non-glazed piece must not require meter");
    assert.deepEqual(stored.cards,[[Number(card1),"Bowl",1],[Number(card2),"Tile",1]],"compose reads current prepared values");
    assert.deepEqual(stored.firings,[[Number(firing),"Morning kiln","queued"]]);
    assert.deepEqual(stored.notes,[[Number(note),Number(firing),"Inspect glaze before unloading"]]);
    assert.deepEqual(stored.journal,["repairable-dispatch"]);
    const readNotes={read:"FiringNote",select:["id","memo",{firing:{select:["id","title","state"]}}],sort:[{field:"id"}]};
    const expectedNote=[{id:note,memo:"Inspect glaze before unloading",firing:{id:firing,title:"Morning kiln",state:"queued"}}];
    assert.deepEqual((await ts.read(readNotes)).rows,expectedNote);
    assert.deepEqual((await (await tsClient(f,"other")).read(readNotes)).rows,[]);

    await f.restart();
    const replay=pythonRun(f,`
request=json.loads(os.environ["REQUEST"])
r=client.bundle(request["atomic"],key="repairable-dispatch")
rows=binding.read_firing_note(client,json.loads(os.environ["QUERY"]))
print(json.dumps({"result":r,"rows":rows}))
`,{token:"maker",env:{REQUEST:JSON.stringify(intended),QUERY:JSON.stringify(readNotes)}});
    assert.equal(replay.result.ok,true,JSON.stringify(replay.result));
    assert.equal(replay.result.replayed,true);
    for(const key of ["created","applied","ops","tags"])assert.deepEqual(replay.result[key],written[key]);
    assert.deepEqual(replay.rows,expectedNote);
    assert.deepEqual(db(),stored,"restart/replay must not re-create, re-reserve, or repeat effects");
    const restarted=await tsClient(f,"maker");
    const mismatch=await restarted.bundle(request([101,102],2),{key:"repairable-dispatch"});
    assert.equal(mismatch.ok,false);assert.equal(mismatch.code,"WIRE.IDEMPOTENCY_MISMATCH");
    assert.deepEqual(db(),stored);

    // Two independently opened clients compete for the same last six units.
    const {contract}=await import(join(f.dir,"binding.ts"));
    const extra=await f.addInstance();
    let competing;
    try{
      const another=connect(extra.base,f.tokens.maker,contract);
      competing=await Promise.all([
        restarted.bundle({atomic:[debit(6)]},{key:"reserve-a"}),
        another.bundle({atomic:[debit(6)]},{key:"reserve-b"}),
      ]);
    }finally{await extra.stop()}
    assert.equal(competing.filter(r=>r.ok).length,1,JSON.stringify(competing));
    assert.equal(competing.find(r=>!r.ok).code,"WIRE.INVALID_STATE");
    const final=db();
    assert.deepEqual(final.bins,[[10,0],[20,7]]);
    assert.equal(final.journal.length,2);
    for(const key of ["pieces","meters","cards","firings","notes"])assert.deepEqual(final[key],stored[key]);
    // Another principal may use the same idempotency key for their own
    // ordinary Python bundle. It must not replay, see or modify the maker's
    // result. Use their own fixture row, not a client-side business workaround.
    const otherRequest=request([201],1);
    otherRequest.atomic[0]=debit(2,20);otherRequest.atomic[2]=debit(1,20);otherRequest.atomic[6]=debit(1,20);
    otherRequest.atomic[3].values.owner=id(2);otherRequest.atomic[3].values.title="Evening kiln";
    otherRequest.atomic[4].values.owner=id(2);otherRequest.atomic[4].values.memo="Check small bowl";
    const pyWrite=pythonRun(f,`
req=json.loads(os.environ["REQUEST"])
result=client.bundle(req["atomic"],key="repairable-dispatch")
rows=binding.read_firing_note(client,json.loads(os.environ["QUERY"]))
print(json.dumps({"result":result,"rows":rows}))
`,{token:"other",env:{REQUEST:JSON.stringify(otherRequest),QUERY:JSON.stringify(readNotes)}});
    assert.equal(pyWrite.result.ok,true,JSON.stringify(pyWrite.result));
    assert.notEqual(pyWrite.result.replayed,true);
    assert.deepEqual(pyWrite.result.created.map(row=>row.resource),["KilnCard","Firing","FiringNote"]);
    const [otherCard,otherFiring,otherNote]=pyWrite.result.created.map(row=>row.id);
    const ownNote=[{id:otherNote,memo:"Check small bowl",firing:{id:otherFiring,title:"Evening kiln",state:"queued"}}];
    assert.deepEqual(pyWrite.rows,ownNote);
    const otherStored=db();
    assert.deepEqual(otherStored.bins,[[10,0],[20,3]]);
    assert.deepEqual(otherStored.pieces,[[101,"ready",1],[102,"ready",1],[103,"wet",4],[104,"wet",2],[201,"ready",1]]);
    assert.deepEqual(otherStored.meters,[[1,15],[2,20],[3,99],[4,18]]);
    assert.deepEqual(otherStored.cards,[...stored.cards,[Number(otherCard),"Other",1]]);
    assert.deepEqual(otherStored.journal.filter(key=>key==="repairable-dispatch"),["repairable-dispatch","repairable-dispatch"]);
    assert.equal(otherStored.journal.length,3);
    await f.restart();
    const freshOther=await tsClient(f,"other");
    const crossReplay=await freshOther.bundle(otherRequest,{key:"repairable-dispatch"});
    assert.equal(crossReplay.ok,true);assert.equal(crossReplay.replayed,true);
    for(const key of ["created","applied","ops","tags"])assert.deepEqual(crossReplay[key],pyWrite.result[key]);
    assert.deepEqual((await freshOther.read(readNotes)).rows,ownNote);
    assert.deepEqual((await (await tsClient(f,"maker")).read(readNotes)).rows,expectedNote);
    assert.deepEqual(db(),otherStored);
    // The client genuinely loses the response after the actual service
    // commits a composed bundle. The pending key must recover its exact
    // receipt, not reapply the conditional effect or create a second card.
    let lost=true;
    const flaky=connect(f.base,f.tokens.maker,contract,async(input,init)=>{
      const response=await fetch(input,init);
      if(lost && new URL(String(input)).pathname.endsWith("/apply")){
        await response.arrayBuffer();
        throw new Error("simulated lost committed reply");
      }
      return response;
    });
    const uncertain={atomic:[compose([103])]};
    await assert.rejects(flaky.bundle(uncertain,{key:"lost-kiln",retries:0}),WriteUnsettled);
    const committed=db();
    assert.equal(committed.cards.length,otherStored.cards.length+1);
    assert.deepEqual(committed.meters,[[1,15],[2,24],[3,99],[4,18]]);
    assert.ok(committed.journal.includes("lost-kiln"));
    lost=false;
    const recovered=await flaky.retryPending();
    assert.equal(recovered.length,1);
    const receipt=recovered[0];
    assert.equal(receipt.ok,true,JSON.stringify(receipt));
    assert.deepEqual(receipt.applied,[{changed:[id(103)],unchanged:[]}]);
    assert.deepEqual(receipt.ops,[{kind:"compose",applied:[0,1],created:[0,1]}]);
    assert.equal(receipt.created[0].resource,"KilnCard");
    assert.deepEqual(committed.cards.at(-1),[Number(receipt.created[0].id),"Cup",1]);
    assert.deepEqual(db(),committed);
  }finally{await f.stop()}
});

// Multi-operation contention must settle a whole bundle, not partially apply
// the losing request. Idempotency is durable across separate service processes.
for(const wire of ["decimal","safe"]) test(`ordinary multi-instance composite contention (${wire})`,{timeout:120000},async()=>{
  const f=await startFixture({definition,seed,wire,actors:{maker:1,other:2},sdkImport:sdkEntry});
  try{
    const id=n=>wire==="safe"?n:String(n);
    const debit=n=>({apply:"ClayBin.reserve",target:{ids:[id(10)]},input:{amount:n}});
    const req=(a,b)=>({atomic:[debit(a),debit(b)]});
    const db=()=>JSON.parse(f.sql("SELECT json_build_object('bins',(SELECT json_agg(json_build_array(id,remaining) ORDER BY id) FROM ${S}.clay_bin),'journal',(SELECT COALESCE(json_agg(key ORDER BY key),'[]') FROM ${S}.aip_idem))"));
    const receipt=value=>{
      assert.equal(value.ok,true,JSON.stringify(value));
      assert.deepEqual(value.applied,[{changed:[id(10)],unchanged:[]},{changed:[id(10)],unchanged:[]}]);
      assert.deepEqual(value.created,[]);assert.deepEqual(value.tags,["ClayBin"]);
    };
    assert.deepEqual(db(),{bins:[[10,10],[20,7]],journal:[]});
    // The current public contract offers an atomic bundle only; an alternate
    // non-atomic request shape is unsupported and must not execute any debit.
    const unsupported=await f.post("/apply",{key:"unsupported-batch",request:{partial:[debit(1),debit(2)]}},{token:"maker"});
    assert.equal(unsupported.body.ok,false);assert.equal(unsupported.body.code,"WIRE.UNKNOWN_KEY");
    assert.deepEqual(db(),{bins:[[10,10],[20,7]],journal:[]});
    const extra=await f.addInstance();
    let winningKey;
    try{
      const {contract}=await import(join(f.dir,"binding.ts"));
      const one=connect(f.base,f.tokens.maker,contract),two=connect(extra.base,f.tokens.maker,contract);
      const competing=await Promise.all([one.bundle(req(3,4),{key:"compete-left"}),two.bundle(req(3,4),{key:"compete-right"})]);
      const winners=competing.map((value,index)=>({value,index})).filter(x=>x.value.ok);
      assert.equal(winners.length,1,JSON.stringify(competing));receipt(winners[0].value);
      winningKey=winners[0].index===0?"compete-left":"compete-right";
      assert.equal(competing.find(v=>!v.ok).code,"WIRE.INVALID_STATE");
      // Both first debits can fit the original budget, but only a complete
      // two-debit transaction may persist. The losing first debit rolls back.
      assert.deepEqual(db(),{bins:[[10,3],[20,7]],journal:[winningKey]});
      const same=await Promise.all([one.bundle(req(1,1),{key:"shared-composite"}),two.bundle(req(1,1),{key:"shared-composite"})]);
      for(const value of same)receipt(value);
      assert.equal(same.filter(value=>value.replayed===true).length,1,JSON.stringify(same));
      assert.deepEqual(db(),{bins:[[10,1],[20,7]],journal:[winningKey,"shared-composite"].sort()});
    }finally{await extra.stop()}
    await f.restart();
    const replay=pythonRun(f,`
result=client.bundle(json.loads(os.environ["ATOMIC"]), key="shared-composite")
rows=binding.read_clay_bin(client,{"read":"ClayBin","select":["id","remaining"]})
print(json.dumps({"result":result,"rows":rows}))
`,{token:"maker",env:{ATOMIC:JSON.stringify(req(1,1).atomic)}});
    receipt(replay.result);assert.equal(replay.result.replayed,true);
    assert.deepEqual(replay.rows,[{id:id(10),remaining:1}]);
    assert.deepEqual(db(),{bins:[[10,1],[20,7]],journal:[winningKey,"shared-composite"].sort()});
  }finally{await f.stop()}
});
