// Ordinary research-document attachments via the documented local binary object API.
// Actual CLI, generated TS/Python contracts, local filesystem and PostgreSQL. No worker or external provider.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, test } from "node:test";
import { binary, cleanupTemp, run, startFixture } from "../test-support/service-fixture.mjs";
import { pythonRun, sdkEntry, tsClient, until } from "./final-support.mjs";

const definition=`
resource Researcher { fields { id: Id } rows read when true }
actor Researcher
resource ResearchDocument {
  fields { id: Id; researcher: Researcher; title: Text(1..80); objectId: Text(36..36) }
  rows read when researcher = actor
  expose create { allow researcher = actor; fields researcher, title, objectId }
  expose read { select id,title,objectId; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
}
`;
const query={read:"ResearchDocument",select:["id","title","objectId"],sort:[{field:"id",dir:"asc"}],limit:20};
const seed="INSERT INTO ${S}.researcher(id) VALUES(1),(2);";
const K=1024;
const bytes=(n,salt)=>Buffer.from(Uint8Array.from({length:n},(_,i)=>(i*31+salt)%256));
after(cleanupTemp);

for(const wire of ["decimal","safe"]) test(`ordinary owner-scoped local binary attachments (${wire})`,{timeout:120000},async()=>{
  const dir=mkdtempSync(join(tmpdir(),"aip-research-objects-"));
  let f, extra;
  try{
    f=await startFixture({definition,seed,wire,sdkImport:sdkEntry,actors:{user:1,other:2,sameActor:1},unboundSubjects:["unbound"],config:{objects:{kind:"local",directory:dir,max_bytes:160*K,max_total_bytes:256*K,max_objects:2}}});
    const id=n=>wire==="safe"?n:String(n);
    const transfer=async(method,path,{token="user",contract=f.fingerprint,body,base=f.base,contentType="application/octet-stream"}={})=>{
      const h={}; const identity=f.tokens[token]??token;
      if(identity)h.authorization="Bearer "+identity;
      if(contract)h["x-aip-contract"]=contract;
      if(body!==undefined)h["content-type"]=contentType;
      return fetch(base+path,{method,headers:h,body});
    };
    const put=async(payload,options={})=>transfer("POST","/objects/put",{...options,body:payload});
    const error=async(r,status,code)=>{const body=await r.json();assert.equal(r.status,status,JSON.stringify(body));assert.equal(body.code,code,JSON.stringify(body));};
    const meta=async(r,payload)=>{
      assert.equal(r.status,201);const m=await r.json();assert.equal(m.ok,true);
      assert.match(m.id,/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/);
      assert.equal(m.size,payload.length);assert.equal(m.contentType,"application/octet-stream");
      assert.equal(m.etag,createHash("sha256").update(payload).digest("hex"));return m;
    };
    const checkHeaders=(r,m)=>{
      assert.equal(r.headers.get("content-type"),m.contentType);
      assert.equal(r.headers.get("etag"),'"'+m.etag+'"');
      assert.equal(r.headers.get("content-disposition"),"attachment");
      assert.equal(r.headers.get("cache-control"),"private, no-store");
      assert.equal(r.headers.get("x-content-type-options"),"nosniff");
    };
    const get=async(m,payload,options={})=>{
      const r=await transfer("GET","/objects/"+m.id,options);assert.equal(r.status,200);checkHeaders(r,m);
      assert.deepEqual(Buffer.from(await r.arrayBuffer()),payload);
      const head=await transfer("HEAD","/objects/"+m.id,options);assert.equal(head.status,200);checkHeaders(head,m);
      assert.equal(head.headers.get("content-length"),String(payload.length));assert.equal((await head.arrayBuffer()).byteLength,0);
    };
    const remove=async(m,options={})=>{const r=await transfer("DELETE","/objects/"+m.id,options);assert.equal(r.status,204);assert.equal((await r.arrayBuffer()).byteLength,0);};
    const missing=async(m,options={})=>{await error(await transfer("GET","/objects/"+m.id,options),404,"WIRE.NOT_FOUND");};
    assert.equal(f.fingerprint,f.serviceFingerprint);
    const binding=await import(`file://${f.dir}/binding.ts`);assert.deepEqual(Object.keys(binding.contract.operations??{}),[]);
    const sdk=await tsClient(f,"user");assert.equal(sdk.jobs,undefined);
    const firstPayload=bytes(100*K,7),secondPayload=bytes(120*K,11),otherPayload=bytes(160*K,13);
    await error(await put(bytes(161*K,1)),413,"WIRE.PAYLOAD_TOO_LARGE");
    const first=await meta(await put(firstPayload),firstPayload);
    await get(first,firstPayload);
    await error(await put(bytes(160*K,3)),413,"WIRE.PAYLOAD_TOO_LARGE"); // owner byte total, not per-object
    const second=await meta(await put(secondPayload),secondPayload);
    await error(await put(bytes(1,3)),413,"WIRE.PAYLOAD_TOO_LARGE"); // owner count, not byte total
    const other=await meta(await put(otherPayload,{token:"other"}),otherPayload);
    await get(other,otherPayload,{token:"other"});
    await missing(first,{token:"other"});await missing(first,{token:"sameActor"});
    await error(await transfer("DELETE","/objects/"+first.id,{token:"other"}),404,"WIRE.NOT_FOUND");
    await error(await transfer("GET","/objects/"+first.id,{token:""}),401,"WIRE.UNAUTHENTICATED");
    // Authenticator refusals before the binary handler retain the established WIRE JSON envelope (HTTP 200).
    await error(await transfer("GET","/objects/"+first.id,{token:"unbound"}),200,"WIRE.UNAUTHENTICATED");
    await error(await transfer("GET","/objects/"+first.id,{contract:false}),200,"WIRE.CONTRACT_MISMATCH");
    await error(await transfer("GET","/objects/"+first.id,{contract:"0".repeat(64)}),200,"WIRE.CONTRACT_MISMATCH");
    // Local transfer owns bytes separately from ordinary metadata. The app stores the opaque object ID, no gateway or upload worker.
    const receipt=await sdk.bundle(b=>{b.create("ResearchDocument",{researcher:id(1),title:"Wetland report",objectId:first.id});},{key:"research-attachment"});
    assert.equal(receipt.ok,true,JSON.stringify(receipt));
    const expected=[{id:receipt.created[0].id,title:"Wetland report",objectId:first.id}];
    assert.deepEqual((await sdk.read(query)).rows,expected);
    const py=pythonRun(f,`print(json.dumps(client.read(json.loads(os.environ["QUERY"]))))`,{env:{QUERY:JSON.stringify(query)}});
    assert.deepEqual(py,expected);
    assert.deepEqual((await (await tsClient(f,"other")).read(query)).rows,[]);
    // Restart preserves bytes, metadata, owner boundaries, and quota.
    await f.restart();await get(first,firstPayload);await get(second,secondPayload);await get(other,otherPayload,{token:"other"});
    await error(await put(bytes(1,3)),413,"WIRE.PAYLOAD_TOO_LARGE");await remove(second);await missing(second);
    // Two native service instances share the same owner quota lock. One remaining slot allows one upload, never two.
    extra=await f.addInstance();const competing=bytes(20*K,17);
    const concurrent=await Promise.all([put(competing),put(competing,{base:extra.base})]);
    const successes=concurrent.filter(r=>r.status===201);assert.equal(successes.length,1,`statuses ${concurrent.map(r=>r.status)}`);
    const rejected=concurrent.find(r=>r.status!==201);assert.ok([413,503].includes(rejected.status));
    assert.ok(["WIRE.PAYLOAD_TOO_LARGE","WIRE.OBJECT_CAPACITY"].includes((await rejected.json()).code));
    const winner=await meta(successes[0],competing);await get(winner,competing);await remove(winner);await extra.stop();extra=undefined;
    // S-36/O-07 deliberately retains stable ownership across same-subject/actor rebind. Revocation invalidates the old
    // credential; a newly valid credential gets the same owner's bytes and remaining quota, not a new namespace.
    const op=(command,args)=>run(binary,["service","principal","--config",f.configPath,command,...args]);
    op("revoke",["--subject","user"]);
    await error(await transfer("GET","/objects/"+first.id),200,"WIRE.UNAUTHENTICATED");
    op("bind",["--subject","user","--actor","1"]);
    const minIat=Number(f.sql("SELECT min_iat FROM ${S}.aip_principals WHERE subject='user'"));
    await until("local fixture issuance time",()=>Math.floor(Date.now()/1000)>=minIat,{tries:40,ms:100});
    const issued=Math.floor(Date.now()/1000);const renewed=f.forge({sub:"user",iat:issued,nbf:issued,exp:issued+600});
    const renewedSession=await f.post("/session",{}, {token:renewed,contract:false});assert.equal(renewedSession.body.ok,true,JSON.stringify(renewedSession.body));
    await error(await transfer("GET","/objects/"+first.id),200,"WIRE.UNAUTHENTICATED");
    await get(first,firstPayload,{token:renewed});await get(other,otherPayload,{token:"other"});
    await missing(first,{token:"other"});await missing(first,{token:"sameActor"});
    await error(await put(bytes(160*K,3),{token:renewed}),413,"WIRE.PAYLOAD_TOO_LARGE"); // same retained bytes/quota
    const fresh=await meta(await put(firstPayload,{token:renewed}),firstPayload);await get(fresh,firstPayload,{token:renewed});
    await error(await put(bytes(1,3),{token:renewed}),413,"WIRE.PAYLOAD_TOO_LARGE"); // same retained count
    await remove(fresh,{token:renewed});await remove(other,{token:"other"});
    assert.deepEqual((await (await tsClient(f,renewed)).read(query)).rows,expected);
  }finally{await extra?.stop();await f?.stop();rmSync(dir,{recursive:true,force:true});}
});
