// Ordinary catalogue account link through existing PostgreSQL UserOAuth,
// real CLI and generated SDKs; no jobs, workers or external provider credentials.
import assert from "node:assert/strict";
import { createHash, randomBytes } from "node:crypto";
import { execFile } from "node:child_process";
import { promisify } from "node:util";
import { join } from "node:path";
import { after, test } from "node:test";
import { cleanupTemp, root, startFixture } from "../test-support/service-fixture.mjs";
import { fakeProvider, sdkEntry, tsClient } from "./final-support.mjs";

const definition = `actor principal
resource CatalogueItem {
  fields { id: Id; label: Text(1..60) }
  rows read when true
  expose read { select id,label; sort id; budget { rows 10; depth 1; deadline 2s; cost 1000 } }
}
`;
const NAME="catalogue";
const CLIENT="reading-room-fixture-client";
const SECRET=randomBytes(24).toString("hex");
const KEYS={AIP_CATALOGUE_FIXTURE_ID:CLIENT,AIP_CATALOGUE_FIXTURE_SECRET:SECRET,AIP_CATALOGUE_FIXTURE_KEY:randomBytes(32).toString("base64")};
const errorCode=code=>error=>error?.code===code;
// Async Python keeps the Node mock provider's event loop available during code exchange/revocation.
async function pyRun(f, script, env={}) {
  const preamble=`
import json,os,sys
sys.path.insert(0,${JSON.stringify(join(root,"product/python"))})
sys.path.insert(0,${JSON.stringify(f.dir)})
from aip_sdk import connect
import binding
client=connect(os.environ["AIP_BASE"],os.environ["AIP_TOKEN"],binding.CONTRACT_FINGERPRINT)
`;
  const {stdout}=await promisify(execFile)("python3",["-I","-c",preamble+script],{
    timeout:30000,encoding:"utf8",env:{PATH:process.env.PATH,AIP_BASE:f.base,AIP_TOKEN:f.tokens.other,...env},
  });
  return JSON.parse(stdout.trim().split("\n").at(-1));
}
after(cleanupTemp);

for(const wire of ["decimal","safe"]) test(`ordinary configured OAuth link needs no job declaration (${wire})`,{timeout:120_000},async()=>{
  const prior=Object.fromEntries(Object.keys(KEYS).map(key=>[key,process.env[key]]));
  Object.assign(process.env,KEYS);
  const expected=new Map(), revoked=[];
  let provider, fixture, unconfigured;
  try {
    provider=await fakeProvider(record=>{
      const form=new URLSearchParams(record.body);
      // This test-only provider accepts only the simulated browser's issued code, fixed redirect, client and PKCE verifier.
      assert.equal(record.headers.authorization,"Basic "+Buffer.from(`${CLIENT}:${SECRET}`).toString("base64"));
      if(record.url==="/token"){
        const code=form.get("code"), challenge=expected.get(code);
        assert.equal(form.get("grant_type"),"authorization_code");
        assert.equal(form.get("redirect_uri"),provider.url+"/callback");
        assert.ok(challenge,"provider code must have been issued once");
        assert.equal(createHash("sha256").update(form.get("code_verifier")).digest("base64url"),challenge);
        expected.delete(code);
        return {body:{access_token:"fixture-at-"+code,refresh_token:"fixture-rt-"+code,token_type:"Bearer",expires_in:3600,scope:"read"}};
      }
      assert.equal(record.url,"/revoke");
      revoked.push(form.get("token"));
      return {body:{}};
    });
    const common={definition,wire,actors:{user:1,other:2},unboundSubjects:["unbound"],sdkImport:sdkEntry};
    unconfigured=await startFixture(common);
    const none=await tsClient(unconfigured,"user");
    // Unconfigured routes preserve fail-closed behavior even though the SDK now has the normal surface.
    const noneRaw=await unconfigured.post("/oauth/status",{provider:NAME});
    assert.equal(noneRaw.body.code,"WIRE.NOT_AVAILABLE");
    await assert.rejects(none.oauth.status(NAME),errorCode("WIRE.NOT_AVAILABLE"));
    fixture=await startFixture({...common,config:{user_oauth:{
      encryption_key_env:"AIP_CATALOGUE_FIXTURE_KEY",providers:[{name:NAME,authorize_url:provider.url+"/authorize",token_url:provider.url+"/token",revoke_url:provider.url+"/revoke",redirect_uri:provider.url+"/callback",client_id_env:"AIP_CATALOGUE_FIXTURE_ID",client_secret_env:"AIP_CATALOGUE_FIXTURE_SECRET",scopes:["read"],allow_loopback:true,dns_refresh_seconds:0}]
    }}});
    const f=fixture;
    const raw=async(path,body,options={})=> (await f.post("/oauth/"+path,body,options)).body;
    const binding=await import(`file://${f.dir}/binding.ts`);
    assert.deepEqual(Object.keys(binding.contract.operations??{}),[]);
    assert.equal(f.fingerprint,unconfigured.fingerprint,"provider configuration does not invent a new job or contract fingerprint");
    assert.equal(f.fingerprint,f.serviceFingerprint);
    const sdk=await tsClient(f,"user");
    assert.equal(sdk.jobs,undefined,"OAuth must not make an undeclared job API available");
    const verifyLink=(link)=>{
      assert.deepEqual(Object.keys(link).sort(),["expiresAt","needsReauthorization","provider","scopes"]);
      assert.equal(link.provider,NAME); assert.deepEqual(link.scopes,["read"]); assert.equal(link.needsReauthorization,false);
      assert.ok(Number.isSafeInteger(link.expiresAt)&&link.expiresAt>Math.floor(Date.now()/1000));
      assert.ok(!JSON.stringify(link).includes("fixture-at-")&&!JSON.stringify(link).includes("fixture-rt-"));
    };
    const browserCode=(begun,code)=>{
      assert.equal(begun.expiresInSeconds,600);
      const browser=new URL(begun.authorizeUrl);
      assert.equal(browser.origin,provider.url); assert.equal(browser.pathname,"/authorize");
      assert.equal(browser.searchParams.get("client_id"),CLIENT);
      assert.equal(browser.searchParams.get("redirect_uri"),provider.url+"/callback");
      assert.equal(browser.searchParams.get("code_challenge_method"),"S256");
      expected.set(code,browser.searchParams.get("code_challenge"));
      return browser.searchParams.get("state");
    };
    assert.equal((await raw("begin",{provider:NAME},{token:""})).code,"WIRE.UNAUTHENTICATED");
    assert.equal((await raw("status",{provider:NAME},{token:"unbound"})).code,"WIRE.UNAUTHENTICATED");
    assert.equal((await raw("status",{provider:NAME},{contract:false})).code,"WIRE.CONTRACT_MISMATCH");
    assert.equal((await raw("status",{provider:NAME},{contract:"0".repeat(64)})).code,"WIRE.CONTRACT_MISMATCH");
    assert.equal((await raw("begin",{provider:NAME,owner:"other"})).code,"WIRE.BAD_REQUEST");
    assert.equal((await raw("status",{provider:NAME},{headers:{"x-aip-on-behalf-of":"2"}})).code,"WIRE.FORBIDDEN");
    assert.equal((await f.post("/events/head",{stream:"catalogue"})).body.code,"WIRE.NOT_AVAILABLE");
    assert.equal((await f.post("/jobs/status",{id:"00000000-0000-4000-8000-000000000001"})).body.code,"WIRE.NOT_AVAILABLE");
    const initial=await raw("status",{provider:NAME}); assert.equal(initial.ok,true,JSON.stringify(initial)); assert.equal(initial.link,null);
    assert.equal(await sdk.oauth.status(NAME),null);
    const code="reading_room_user_code", state=browserCode(await sdk.oauth.begin(NAME),code);
    assert.equal((await raw("complete",{state,code},{token:"other"})).code,"WIRE.OAUTH_STATE_INVALID");
    assert.equal(provider.requests.length,0,"different principal does not contact provider or consume state");
    verifyLink(await sdk.oauth.complete(state,code));
    assert.equal(provider.requests.length,1);
    await assert.rejects(sdk.oauth.complete(state,code),errorCode("WIRE.OAUTH_STATE_INVALID"));
    assert.equal(provider.requests.length,1);
    assert.equal((await raw("status",{provider:NAME},{token:"other"})).link,null);
    assert.equal(await pyRun(f,`print(json.dumps(client.oauth.status("catalogue")))`),null);
    const otherCode="reading_room_other_code";
    const otherState=browserCode(await pyRun(f,`print(json.dumps(client.oauth.begin("catalogue")))`),otherCode);
    verifyLink(await pyRun(f,`print(json.dumps(client.oauth.complete(os.environ["STATE"],os.environ["CODE"])))`,{STATE:otherState,CODE:otherCode}));
    assert.equal(provider.requests.length,2);
    await f.restart();
    const restarted=await tsClient(f,"user");
    verifyLink(await restarted.oauth.status(NAME)); verifyLink(await pyRun(f,`print(json.dumps(client.oauth.status("catalogue")))`));
    assert.deepEqual(await restarted.oauth.unlink(NAME),{unlinked:true,revoked:true});
    assert.deepEqual(revoked,["fixture-rt-"+code]);
    assert.equal(await restarted.oauth.status(NAME),null);
    verifyLink(await pyRun(f,`print(json.dumps(client.oauth.status("catalogue")))`));
    assert.deepEqual(await pyRun(f,`print(json.dumps(client.oauth.unlink("catalogue")))`),{unlinked:true,revoked:true});
    assert.equal(await pyRun(f,`print(json.dumps(client.oauth.status("catalogue")))`),null);
    assert.deepEqual(revoked,["fixture-rt-"+code,"fixture-rt-"+otherCode]);
  } finally {
    await fixture?.stop(); await unconfigured?.stop(); await provider?.close();
    for(const [key,value] of Object.entries(prior)) value===undefined?delete process.env[key]:process.env[key]=value;
  }
});
