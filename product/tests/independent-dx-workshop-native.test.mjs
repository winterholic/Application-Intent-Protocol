import assert from "node:assert/strict";
import {readFileSync,writeFileSync} from "node:fs";
import {createHash} from "node:crypto";
import {join} from "node:path";
import {fileURLToPath} from "node:url";
import {after,test} from "node:test";
import {connect} from "../sdk/index.ts";
import {startFixture,cleanupTemp,root,run} from "../test-support/service-fixture.mjs";
// Independently authored from public documentation; both definition bytes are pinned.
// This is an exploratory native positive verifier, not migration or comparative benchmark evidence.
const artifacts=fileURLToPath(new URL("./fixtures/independent-dx-workshop/",import.meta.url));
const pins=[
["9461f0c6e56dcf085cb2bd6cc65442199e86f1b2864d8f7747eb20cda17ff415","9a64a551fa0480c00f144c73a652362d998db465682a38722a9544a2104a7c45"],
["7eb4c66bf8147fca9eb8e2f56661c8a65db92b12d10c8cffd22571bd55638754","941b8cf12e66f53a75e8a751b375b5efda308416057ebd650c31edae36e6a869"]
];
after(cleanupTemp);
for (const phase of [1,2]) test("workshop authored phase "+phase+" native SDK", {timeout:120000}, async()=>{
 const extended=phase===2;
 const definition=readFileSync(join(artifacts,"phase"+phase+".aip"),"utf8");
 assert.equal(createHash("sha256").update(definition).digest("hex"),pins[phase-1][0]);
 const seed="INSERT INTO ${S}.member(id) VALUES (1); INSERT INTO ${S}.checkout(id,borrower_id,equipment_label,status) VALUES (1,1,'drill','OUT'),(2,1,'saw','OUT')"+(extended?",(3,1,'plane','OUT')":"")+";";
 const f=await startFixture({definition,seed,sdkImport:join(root,"product/sdk/index.ts"),wire:"decimal"});
 try {
   assert.equal(f.fingerprint,pins[phase-1][1]); assert.equal(f.serviceFingerprint,f.fingerprint);
   const contract=(await import(join(f.dir,"binding.ts"))).contract;
   const ts=connect(f.base,f.tokens.user,contract);
   const query={read:"Checkout",select:["id","equipmentLabel","status",...(extended?["returnNote"]:[])],sort:[{field:"id",dir:"asc"}]};
   const filtered={...query,filter:[{field:"status",op:"eq",value:"OUT"}]};
   const row=(id,label,status,note=null)=>({id:String(id),equipmentLabel:label,status,...(extended?{returnNote:note}:{})});
   const before=[row(1,"drill","OUT"),row(2,"saw","OUT"),...(extended?[row(3,"plane","OUT")]:[])];
   const mid=[row(1,"drill","RETURNED",extended?"bit replaced":null),...before.slice(1)];
   const final=[mid[0],row(2,"saw","RETURNED",extended?"blade checked":null),...(extended?[row(3,"plane","RETURNED")]:[])];
   const persisted=()=>JSON.parse(f.sql("SELECT json_agg(json_build_array(id,borrower_id,equipment_label,status"+(extended?",return_note":"")+") ORDER BY id) FROM ${S}.checkout"));
   const expectedDb=(rows)=>rows.map(r=>[Number(r.id),1,r.equipmentLabel,r.status,...(extended?[r.returnNote]:[])]);
   assert.deepEqual(persisted(),expectedDb(before));
   assert.deepEqual((await ts.read(query)).rows,before);
   assert.deepEqual((await ts.read(filtered)).rows,before);
   const first=await ts.apply({apply:"Checkout.returnEquipment",target:{ids:["1"]},...(extended?{values:{returnNote:"bit replaced"}}:{})},{key:"workshop-ts-return"});
   assert.equal(first.ok,true,JSON.stringify(first));assert.deepEqual(first.changed,["1"]);
   assert.deepEqual((await ts.read(query)).rows,mid);
   assert.deepEqual((await ts.read(filtered)).rows,mid.slice(1));
   assert.deepEqual(persisted(),expectedDb(mid));
   writeFileSync(join(f.dir,"run.py"),`
import json, sys
sys.path.insert(0,${JSON.stringify(join(root,"product/python"))})
from aip_sdk import Client
from binding import CONTRACT_FINGERPRINT, read_checkout, apply_checkout_return_equipment
client=Client(${JSON.stringify(f.base)},${JSON.stringify(f.tokens.user)},contract_fingerprint=CONTRACT_FINGERPRINT)
query=${JSON.stringify(query)}
filtered=${JSON.stringify(filtered)}
prior=read_checkout(client,query)
pending=read_checkout(client,filtered)
result=apply_checkout_return_equipment(client,{"ids":["2"]}${extended?', {"returnNote":"blade checked"}':''},key="workshop-py-return")
${extended?'omitted=apply_checkout_return_equipment(client,{"ids":["3"]},{},key="workshop-py-omit")\nabsent=client.apply({"apply":"Checkout.returnEquipment","target":{"ids":["3"]}},key="workshop-py-absent")\nprior_null=read_checkout(client,query)\nnull_note=apply_checkout_return_equipment(client,{"ids":["3"]},{"returnNote":None},key="workshop-py-null")':'omitted=None\nabsent=None\nprior_null=None\nnull_note=None'}
print(json.dumps({"fingerprint":CONTRACT_FINGERPRINT,"prior":prior,"pending":pending,"result":result,"omitted":omitted,"absent":absent,"prior_null":prior_null,"null_note":null_note,"final":read_checkout(client,query),"pending_final":read_checkout(client,filtered)}))
`);
   const py=JSON.parse(run("python3",[join(f.dir,"run.py")],{cwd:f.dir,env:{PYTHONDONTWRITEBYTECODE:"1"}}));
   assert.equal(py.fingerprint,f.fingerprint); assert.deepEqual(py.prior,mid); assert.deepEqual(py.pending,mid.slice(1));
   assert.equal(py.result.ok,true,JSON.stringify(py.result)); assert.deepEqual(py.result.changed,["2"]);
   // Existing nonempty patch contract control: nullable field does not permit an empty transition patch.
   // Generated SDK typing discrepancy is tracked separately; no new contract is introduced here.
   if(extended){assert.equal(py.omitted.ok,false);assert.equal(py.omitted.code,"WIRE.BAD_VALUE");assert.equal(py.absent.ok,false);assert.equal(py.absent.code,"WIRE.BAD_REQUEST");assert.deepEqual(py.prior_null,[...final.slice(0,2),before[2]]);assert.equal(py.null_note.ok,true,JSON.stringify(py.null_note));assert.deepEqual(py.null_note.changed,["3"]);}
   assert.deepEqual(py.final,final);assert.deepEqual(py.pending_final,[]);
   const fresh=connect(f.base,f.tokens.user,contract);
   assert.deepEqual((await fresh.read(query)).rows,final);assert.deepEqual((await fresh.read(filtered)).rows,[]);
   assert.deepEqual(persisted(),expectedDb(final));
   console.log(JSON.stringify({phase,definitionSha256:pins[phase-1][0],fingerprint:f.fingerprint,persisted:expectedDb(final),tsChanged:first.changed,pythonChanged:py.result.changed,omittedCode:py.omitted?.code??null,absentCode:py.absent?.code??null,nullChanged:py.null_note?.changed??null}));
 } finally {await f.stop();}
});
