// BIZ-03: the opt-in typed refusal sidecar (`aip service gen --rule-refusals`) and the public catalog carry the declared `error` names
// per transition and operation. No server, DB or permission change; the normal binding is untouched.
//   AIP_BIN=<path to aip> node --test product/tests/rule-refusal-sidecar.test.mjs
import assert from "node:assert/strict";
import {spawnSync} from "node:child_process";
import {mkdtempSync,readFileSync,rmSync,writeFileSync} from "node:fs";
import {tmpdir} from "node:os";
import {join,resolve} from "node:path";
import {test} from "node:test";
const root=resolve(import.meta.dirname,"../..");
const binary=resolve(process.env.AIP_BIN || resolve(root,process.env.CARGO_TARGET_DIR || "target","debug/aip"));
const env=Object.fromEntries(["PATH","HOME","TMPDIR","LANG"].filter(key=>process.env[key]!==undefined).map(key=>[key,process.env[key]]));
const sdk=join(root,"product/sdk/index.ts");
const source=readFileSync(join(root,"product/tests/fixtures/ordinary-rule-refusal/app.aip"),"utf8");
function invoke(program,args,cwd){const r=spawnSync(program,args,{cwd,env,encoding:"utf8",timeout:120000,maxBuffer:8*1024*1024});assert.ifError(r.error);assert.equal(r.status,0,r.stdout+r.stderr);return r.stdout;}
const refused=(appCode,msg)=>({ok:false,code:"WIRE.RULE_REFUSED",appCode,msg});
const forms={
 "app.aip":text=>text,
 "app.e.ts":text=>`import { aip } from "@aip/define"\n\nexport default aip\`\n${text}\n\``,
 "app.e.py":text=>`from aip.define import aip\n\nSPEC = aip("""\n${text}\n""")\n`,
};
for(const wire of ["decimal","safe"])test("the refusal sidecar types the declared names per action in TypeScript and Python ("+wire+")",{timeout:180000},async()=>{
 const dir=mkdtempSync(join(tmpdir(),"aip-refusal-sidecar-"));
 try{
  const bytes=new Map();
  for(const [file,wrap] of Object.entries(forms)){
   writeFileSync(join(dir,file),wrap(source));
   const out=JSON.parse(invoke(binary,["service","gen",join(dir,file),"--wire",wire,"--out",join(dir,"refusals-"+file+".ts"),"--sdk-import",sdk,"--rule-refusals","--binding-import","./binding.ts"],dir));
   assert.equal(out.ruleRefusalSidecarVersion,"aip-rule-refusal-sidecar/1");
   bytes.set(file,readFileSync(join(dir,"refusals-"+file+".ts"),"utf8"));
  }
  assert.equal(new Set(bytes.values()).size,1,"the authoring forms generate one sidecar");
  const app=join(dir,"app.aip");
  invoke(binary,["service","gen",app,"--wire",wire,"--out",join(dir,"binding.ts"),"--sdk-import",sdk],dir);
  invoke(binary,["service","gen",app,"--wire",wire,"--lang","python","--out",join(dir,"binding.py")],dir);
  invoke(binary,["service","gen",app,"--wire",wire,"--out",join(dir,"refusals.ts"),"--sdk-import",sdk,"--rule-refusals","--binding-import","./binding.ts"],dir);
  invoke(binary,["service","gen",app,"--wire",wire,"--lang","python","--out",join(dir,"refusals.py"),"--rule-refusals","--binding-import","binding"],dir);
  const ts=await import("file://"+join(dir,"refusals.ts"));
  assert.deepEqual(ts.applyRefusals,{"Lot.ship":["NOT_READY"]});
  assert.deepEqual(ts.operationRefusals,{fundedJob:["NO_CREDIT"],gateJob:["NOT_READY"],quote:["NOT_READY"],reserve:["NOT_READY","NO_CREDIT"]});
  assert.equal(ts.applyRefusal("Lot.ship",refused("NOT_READY","Lot is not ready to ship"))?.appCode,"NOT_READY");
  assert.equal(ts.applyRefusal("Lot.ship",refused("NO_CREDIT","Not enough credit")),undefined,"a name the transition does not declare");
  assert.equal(ts.applyRefusal("Lot.ship",refused("NOT_READY","another text")),undefined,"a text the definition did not declare");
  assert.equal(ts.applyRefusal("Lot.ship",{ok:false,code:"WIRE.INVALID_STATE"}),undefined);
  const thrown=Object.assign(new Error("Not enough credit"),{code:"WIRE.RULE_REFUSED",appCode:"NO_CREDIT"});
  assert.equal(ts.operationRefusal("reserve",thrown)?.appCode,"NO_CREDIT");
  assert.equal(ts.operationRefusal("quote",thrown),undefined);
  // A sidecar made for another contract (the binding fingerprint covers the contract shape, not the error texts) refuses to load next to a binding it does not belong to.
  const other=join(dir,"other");invoke("mkdir",[other],dir);
  writeFileSync(join(other,"app.aip"),"actor Member\nresource Member { fields { id: Id; credit: Int(0..1000) } }\nresource Note { fields { id: Id; body: Text } rows read when true expose read { select id,body; sort id; budget { rows 5; depth 1; deadline 1s; cost 100 } } }\n");
  invoke(binary,["service","gen",join(other,"app.aip"),"--wire",wire,"--out",join(other,"binding.ts"),"--sdk-import",sdk],dir);
  invoke(binary,["service","gen",join(other,"app.aip"),"--wire",wire,"--lang","python","--out",join(other,"binding.py")],dir);
  writeFileSync(join(other,"refusals.ts"),readFileSync(join(dir,"refusals.ts"),"utf8"));
  writeFileSync(join(other,"refusals.py"),readFileSync(join(dir,"refusals.py"),"utf8"));
  await assert.rejects(()=>import("file://"+join(other,"refusals.ts")),/fingerprint differ/u);
  const script=`
import json, sys
sys.path.insert(0, ${JSON.stringify(join(root,"product/python"))})
sys.path.insert(0, ${JSON.stringify(dir)})
import refusals
from aip_sdk import RuleRefused
ok = refusals.apply_refusal("Lot.ship", {"ok": False, "code": "WIRE.RULE_REFUSED", "appCode": "NOT_READY", "msg": "Lot is not ready to ship"})
wrong = refusals.apply_refusal("Lot.ship", {"ok": False, "code": "WIRE.RULE_REFUSED", "appCode": "NO_CREDIT", "msg": "Not enough credit"})
text = refusals.apply_refusal("Lot.ship", {"ok": False, "code": "WIRE.RULE_REFUSED", "appCode": "NOT_READY", "msg": "other"})
op = refusals.operation_refusal("reserve", RuleRefused("NO_CREDIT", "Not enough credit"))
op_wrong = refusals.operation_refusal("quote", RuleRefused("NO_CREDIT", "Not enough credit"))
print(json.dumps({"ok": ok.app_code if ok else None, "wrong": wrong is None, "text": text is None, "op": op.app_code if op else None, "opWrong": op_wrong is None,
  "applies": {k: list(v) for k, v in refusals.APPLY_REFUSALS.items()}, "ops": {k: list(v) for k, v in refusals.OPERATION_REFUSALS.items()}}))
`;
  const py=JSON.parse(invoke("python3",["-I","-c",script],dir).trim().split("\n").at(-1));
  assert.deepEqual(py,{ok:"NOT_READY",wrong:true,text:true,op:"NO_CREDIT",opWrong:true,applies:{"Lot.ship":["NOT_READY"]},ops:{fundedJob:["NO_CREDIT"],gateJob:["NOT_READY"],quote:["NOT_READY"],reserve:["NOT_READY","NO_CREDIT"]}});
  const mismatch=spawnSync("python3",["-I","-c",`import sys\nsys.path.insert(0, ${JSON.stringify(join(root,"product/python"))})\nsys.path.insert(0, ${JSON.stringify(other)})\nimport refusals`],{env,encoding:"utf8"});
  assert.notEqual(mismatch.status,0);assert.match(mismatch.stderr,/fingerprint differ/u);
  // The public catalog lists the same names; a definition without any `require` lists none.
  const catalog=JSON.parse(invoke(binary,["service","catalog",app,"--wire",wire,"--public"],dir));
  assert.deepEqual(catalog.declarations.resources.Lot.apply.ship.errors,{NOT_READY:"Lot is not ready to ship"});
  assert.deepEqual(catalog.declarations.operations.reserve.errors,{NOT_READY:"Lot is not ready to ship",NO_CREDIT:"Not enough credit"});
  assert.equal(Object.hasOwn(catalog.declarations.resources.Lot.apply,"dispatch"),false,"an internal transition is not public");
  const plain=join(dir,"plain.aip");
  writeFileSync(plain,"actor Member\nresource Member { fields { id: Id; credit: Int(0..1000) } }\nresource Note { fields { id: Id; body: Text } rows read when true expose read { select id,body; sort id; budget { rows 5; depth 1; deadline 1s; cost 100 } } }\n");
  const none=JSON.parse(invoke(binary,["service","gen",plain,"--wire",wire,"--out",join(dir,"none.ts"),"--sdk-import",sdk,"--rule-refusals","--binding-import","./binding.ts"],dir));
  assert.equal(none.ok,true);
  assert.match(readFileSync(join(dir,"none.ts"),"utf8"),/export const applyRefusals = \{  \} as const;/u);
 }finally{rmSync(dir,{recursive:true,force:true});}
});

// BIZ-03 review: the binding fingerprint covers the contract shape, not the declared errors, so a stale sidecar is caught against what the
// server declares (the public catalog) and a message with a no-break space, a variation selector or a combining mark must still load.
test("assertRuleContract and assert_rule_contract catch a stale sidecar; unusual message characters load in both languages",{timeout:180000},async()=>{
 const dir=mkdtempSync(join(tmpdir(),"aip-refusal-stale-"));
 try{
  const odd="Caf\u00e9\u0301 no\u00a0credit \u2764\ufe0f";
  const current=source.replace('"Not enough credit"',JSON.stringify(odd));
  assert.notEqual(current,source);
  writeFileSync(join(dir,"app.aip"),current);
  writeFileSync(join(dir,"old.aip"),source);
  const gen=(file,lang,out,extra=[])=>invoke(binary,["service","gen",join(dir,file),"--wire","decimal","--out",join(dir,out),...(lang==="python"?["--lang","python"]:["--sdk-import",sdk]),...extra],dir);
  const sidecar=(file,lang,out)=>gen(file,lang,out,["--rule-refusals","--binding-import",lang==="python"?"binding":"./binding.ts"]);
  gen("app.aip","ts","binding.ts");gen("app.aip","python","binding.py");
  const out=JSON.parse(sidecar("app.aip","ts","refusals.ts"));
  assert.match(out.ruleContractDigest,/^[0-9a-f]{64}$/u);
  sidecar("app.aip","python","refusals.py");
  const old=JSON.parse(sidecar("old.aip","ts","old-refusals.ts"));
  assert.notEqual(old.ruleContractDigest,out.ruleContractDigest,"the digest moves with the error text");
  sidecar("old.aip","python","old_refusals.py");
  assert.equal(JSON.parse(invoke(binary,["service","gen",join(dir,"old.aip"),"--wire","decimal","--out",join(dir,"old-binding.ts"),"--sdk-import",sdk],dir)).fingerprint,JSON.parse(gen("app.aip","ts","binding2.ts")).fingerprint,"the contract fingerprint does not see the text");
  const catalog=JSON.parse(invoke(binary,["service","catalog",join(dir,"app.aip"),"--wire","decimal","--public"],dir)).declarations;
  const ts=await import("file://"+join(dir,"refusals.ts"));
  assert.equal(ts.ruleErrors.NO_CREDIT,odd);
  ts.assertRuleContract(catalog);
  // the sidecar of the old definition sits next to the binding of the current one: the fingerprints agree, the declarations do not
  writeFileSync(join(dir,"stale.ts"),readFileSync(join(dir,"old-refusals.ts"),"utf8"));
  const stale=await import("file://"+join(dir,"stale.ts"));
  assert.throws(()=>stale.assertRuleContract(catalog),/differs from the errors the server declares: .*(Lot\.ship|reserve)/u);
  const fewer=structuredClone(catalog);delete fewer.operations.reserve.errors;
  assert.throws(()=>ts.assertRuleContract(fewer),/reserve/u);
  writeFileSync(join(dir,"catalog.json"),JSON.stringify(catalog));
  const script=`
import json, sys
sys.path.insert(0, ${JSON.stringify(join(root,"product/python"))})
sys.path.insert(0, ${JSON.stringify(dir)})
import refusals, old_refusals
catalog = json.load(open(${JSON.stringify(join(dir,"catalog.json"))}))
refusals.assert_rule_contract(catalog)
stale = False
try:
    old_refusals.assert_rule_contract(catalog)
except ValueError:
    stale = True
print(json.dumps({"text": refusals.RULE_ERRORS["NO_CREDIT"], "stale": stale, "digest": refusals.RULE_CONTRACT_DIGEST}))
`;
  const py=JSON.parse(invoke("python3",["-I","-c",script],dir).trim().split("\n").at(-1));
  assert.deepEqual(py,{text:odd,stale:true,digest:out.ruleContractDigest});
 }finally{rmSync(dir,{recursive:true,force:true});}
});
