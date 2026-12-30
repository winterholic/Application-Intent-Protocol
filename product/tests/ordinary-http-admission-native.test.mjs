// HTTP-03 / SEC-03 / DEFAULT-04: actual owned fixture route admission.
import assert from "node:assert/strict";
import {createHash} from "node:crypto";
import {readFileSync} from "node:fs";
import {join} from "node:path";
import {after,test} from "node:test";
import {cleanupTemp,root,startFixture} from "../test-support/service-fixture.mjs";
import {connect} from "../sdk/index.ts";
import {sdkEntry,pythonRun} from "./final-support.mjs";
const definition=readFileSync(join(root,"product/tests/fixtures/ordinary-workshop-preferences/app.aip"),"utf8");
const seed="INSERT INTO ${S}.operator(id,console_name) VALUES(1,'First station'),(2,'Second station')";
const allowed="http://127.0.0.1:24991", denied="http://127.0.0.1:24992";
const query={read:"Operator",select:["id","consoleName"]};
after(cleanupTemp);
for(const wire of ["decimal","safe"])test("ordinary shared HTTP admission and explicit opt-out ("+wire+")",{timeout:120000},async()=>{
  const f=await startFixture({definition,seed,wire,actors:{first:1,other:2},sdkImport:sdkEntry,config:{rate_limit:{limit:2},allowed_origins:[allowed]}});
  try{
    const {contract}=await import(join(f.dir,"binding.ts"));
    const id=n=>wire==="safe"?n:String(n);
    const tracked=new Set();
    function assertTrace(response,body){
      const requestId=response.headers.get("x-request-id");
      assert.ok(requestId&&requestId.length<=128);
      assert.ok(!tracked.has(requestId),"requests carry independent trace identifiers");
      tracked.add(requestId);
      if(body.ok===false)assert.equal(body.requestId,requestId);
    }
    async function raw(base,path,token,body,origin=allowed){
      const response=await fetch(base+path,{method:"POST",headers:{origin,"content-type":"application/json","x-aip-contract":f.fingerprint,
        authorization:"Bearer "+token},body:JSON.stringify(body)});
      const result=await response.json();
      assertTrace(response,result);
      if(origin===allowed){
        assert.equal(response.headers.get("access-control-allow-origin"),allowed);
        assert.match(response.headers.get("access-control-expose-headers")??"",/x-request-id/i);
      }
      return {response,result};
    }
    const apply=(name,key)=>({key,request:{atomic:[{apply:"Operator.configure",target:{ids:[id(1)]},values:{consoleName:name}}]}});
    const db=()=>JSON.parse(f.sql("SELECT json_agg(json_build_array(id,console_name) ORDER BY id) FROM ${S}.operator"));
    assert.deepEqual(db(),[[1,"First station"],[2,"Second station"]]);
    const preflight=await fetch(f.base+"/apply",{method:"OPTIONS",headers:{origin:allowed,"access-control-request-method":"POST","access-control-request-headers":"authorization, content-type, x-aip-contract, x-aip-sdk"}});
    assert.equal((await preflight.json()).ok,true);
    assert.equal(preflight.headers.get("access-control-allow-origin"),allowed);
    assert.match(preflight.headers.get("access-control-allow-methods")??"",/POST/);
    assert.ok(!preflight.headers.has("access-control-allow-credentials"));
    const invalidOrigin=await raw(f.base,"/apply",f.tokens.first,apply("Must not be persisted","origin-denied"),denied);
    assert.equal(invalidOrigin.result.code,"WIRE.ORIGIN_NOT_ALLOWED");
    assert.ok(!invalidOrigin.response.headers.has("access-control-allow-origin"));
    assert.deepEqual(db(),[[1,"First station"],[2,"Second station"]]);
    const second=await f.addInstance();
    try{
      let lastSdkTrace;
      const sdk=(base,token)=>connect(base,token,contract,async(input,init)=>{const response=await fetch(input,{...init,headers:{...Object.fromEntries(new Headers(init?.headers)),origin:allowed}});lastSdkTrace=response.headers.get("x-request-id");return response});
      assert.equal((await raw(f.base,"/read",f.tokens.first,{query})).result.ok,true);
      assert.deepEqual((await sdk(second.base,f.tokens.first).read(query)).rows,[{id:id(1),consoleName:"First station"}]);
      const refuse=async(base,token)=>{const rr=await raw(base,"/read",token,{query});assert.equal(rr.response.status,429);assert.equal(rr.result.code,"WIRE.RATE_LIMITED");const delay=Number(rr.response.headers.get("retry-after"));assert.ok(Number.isInteger(delay)&&delay>0&&delay<=60);return rr};
      await refuse(second.base,f.tokens.first);
      // A new valid synthetic token for the same bound subject doesn't change its account window.
      const refreshed=f.forge({sub:"first",jti:"same-fixture-principal-new-token"});
      await refuse(f.base,refreshed);
      await assert.rejects(sdk(second.base,f.tokens.first).read(query),error=>error.code==="WIRE.RATE_LIMITED"&&typeof error.requestId==="string"&&error.requestId===lastSdkTrace);
      const py=pythonRun(f,`
from aip_sdk import AipError
try:
    binding.read_operator(client,json.loads(os.environ["QUERY"]))
except AipError as error:
    print(json.dumps({"code":error.code,"trace":isinstance(error.request_id,str) and bool(error.request_id)}))
else:
    print(json.dumps({"code":"unexpected success","trace":False}))
`,{token:"first",env:{QUERY:JSON.stringify(query)}});
      assert.deepEqual(py,{code:"WIRE.RATE_LIMITED",trace:true});
      assert.deepEqual((await sdk(second.base,f.tokens.other).read(query)).rows,[{id:id(2),consoleName:"Second station"}]);
      // Read quota and rejected foreign origin did not spend this actor's independent write scope.
      assert.equal((await raw(f.base,"/apply",f.tokens.first,apply("First admitted write","write-one"))).result.ok,true);
      assert.equal((await raw(second.base,"/apply",f.tokens.first,apply("Second admitted write","write-two"))).result.ok,true);
      const writeDenied=await raw(second.base,"/apply",f.tokens.first,apply("Must not be persisted","write-denied"));
      assert.equal(writeDenied.response.status,429);assert.equal(writeDenied.result.code,"WIRE.RATE_LIMITED");
      assert.deepEqual(db(),[[1,"Second admitted write"],[2,"Second station"]]);
      await f.restart();
      await refuse(f.base,f.tokens.first);
      // Control an outage only in the fixture's own derived rate namespace.
      assert.match(f.schema,/^aip_sem_[0-9a-f]{24}$/);
      const infra="aip_infra_"+createHash("sha256").update(f.schema).digest("hex").slice(0,52);
      assert.equal(f.sql("SELECT to_regclass('"+infra+".aip_rate_limits') IS NOT NULL"),"t");
      f.sql("ALTER TABLE "+infra+".aip_rate_limits RENAME TO aip_rate_limits_unavailable");
      try{
        const failed=await raw(second.base,"/read",f.tokens.other,{query});
        assert.equal(failed.response.status,503);assert.equal(failed.result.code,"WIRE.DB_UNAVAILABLE");
        assert.deepEqual(db(),[[1,"Second admitted write"],[2,"Second station"]]);
      }finally{f.sql("ALTER TABLE "+infra+".aip_rate_limits_unavailable RENAME TO aip_rate_limits")}
    }finally{await second.stop()}
  }finally{await f.stop()}
  // Explicit null disables only this isolated fixture's limiter; default policy is never changed.
  const off=await startFixture({definition,seed,wire,actors:{first:1},sdkImport:sdkEntry,config:{rate_limit:null}});
  try{
    for(let i=0;i<4;i++)assert.equal((await off.post("/read",{query},{token:"first"})).body.ok,true);
  }finally{await off.stop()}
});

