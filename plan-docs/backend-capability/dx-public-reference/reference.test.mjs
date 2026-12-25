import assert from "node:assert/strict";
import {test} from "node:test";
import {readFileSync,readdirSync,writeFileSync} from "node:fs";
import {createHash} from "node:crypto";
import {projectPublicDirectReference as p} from "./public-contract-reference.mjs";
const actual="actual/",read=stem=>JSON.parse(readFileSync(actual+stem+".catalog.json","utf8")),ref=stem=>p(read(stem)),js=x=>JSON.stringify(x);
const base="catalog-operation.decimal",b=read(base),r=ref(base),clone=x=>JSON.parse(js(x));
const hidden=["privateMemberNoteZx","privateValueZx","privateVaultValueZx","PrivateVaultZx","PrivateOtherZx","internalCanaryZx","implementation_path_canary_42","policy_literal_canary_9415","privateSourceCanaryZx","privateSourceAlternateZx"];
const stems=readdirSync(actual).filter(x=>x.endsWith(".catalog.json")).map(x=>x.slice(0,-13)).sort();
for(const s of stems)test("actual CLI projection and generated TS parity "+s,()=>{
 const c=read(s),o=p(c),ts=readFileSync(actual+s+".ts","utf8");
 assert.match(o.semanticDigest,/^[a-f0-9]{64}$/);
 const {semanticDigest,...rest}=o;assert.equal(createHash("sha256").update(js(rest)).digest("hex"),semanticDigest);
 assert.equal(o.idWire,c.idWire);assert.equal(o.referenceVersion,"aip-offline-public-direct-reference/1");assert.equal(o.authorization,"not-evaluated");
 assert.deepEqual(Object.keys(o.families.read),Object.keys(c.read).sort());assert.deepEqual(Object.keys(o.families.apply),[...c.apply].sort());assert.deepEqual(Object.keys(o.families.create),[...c.create].sort());assert.deepEqual(Object.keys(o.families.aggregate),[...c.aggregate].sort());assert.deepEqual(Object.keys(o.families.compose),[...c.compose].sort());
 let m=ts.match(/export const readDescriptors = (.*?) as const;/);assert.ok(m);let generated=JSON.parse(m[1]);assert.deepEqual(generated,c.readDescriptors);
 for(const [k,v] of Object.entries(o.families.read)){assert.deepEqual(Object.keys(v.fields),Object.keys(generated[k].fields).sort());assert.equal(v.budget.rows,generated[k].maxRows);for(const [name,f] of Object.entries(v.fields))assert.equal(f.nullable,generated[k].fields[name].nullable);}
 m=ts.match(/export const applyInputDescriptors = (.*?) as const;/);if(m)assert.deepEqual(JSON.parse(m[1]),c.applyInputDescriptors);else assert.deepEqual(c.applyInputDescriptors,{});
 for(const [k,d] of Object.entries(o.families.apply))for(const [side,fields] of Object.entries(d)){assert.deepEqual(Object.keys(fields),Object.keys(c.applyInputDescriptors[k][side]).sort());for(const [f,v] of Object.entries(fields))if(c.applyInputDescriptors[k][side][f].range!==null)assert.deepEqual(v.range,c.applyInputDescriptors[k][side][f].range);}
 for(const [k,d] of Object.entries(o.families.create)){assert.deepEqual(Object.keys(d.fields),Object.keys(c.createContractDescriptors[k].fields).sort());assert.deepEqual(d.optional,[...c.createContractDescriptors[k].optional].sort());}
 for(const [k,d] of Object.entries(o.families.compose)){assert.equal(d.maxRows,c.composeContractDescriptors[k].maxRows);assert.equal(d.self,c.composeContractDescriptors[k].self);}
 assert.ok(hidden.every(h=>!js(o).includes(h)));assert.ok(!js(o).includes(c.executionDigest));assert.ok(!js(o).includes(c.contractFingerprint));
 writeFileSync(actual+s+".reference.json",JSON.stringify(o,null,2)+"\n");
});
test("actual hidden policy/internal/implementation/resource variants cannot change projection, but source digest differs",()=>{
 for(const wire of ["decimal","safe"]){let raw=read("catalog-operation."+wire),proj=p(raw);
 for(const v of ["variant-policy","variant-internal","variant-private","variant-implementation"]){let c=read(v+"."+wire);assert.notEqual(c.executionDigest,raw.executionDigest);assert.deepEqual(p(c),proj);}}
});
test("actual hidden compose source path exists in native author catalog/binding but omitted from reference",()=>{
 for(const wire of ["decimal","safe"]){
  const a=read("compose-private."+wire),z=read("compose-private-alt."+wire);
  assert.ok(a.composeContractDescriptors.Project.creates.Log.sources.privateSourceCanaryZx);
  assert.ok(z.composeContractDescriptors.Project.creates.Log.sources.privateSourceAlternateZx);
  assert.notEqual(a.executionDigest,z.executionDigest);assert.deepEqual(p(a),p(z));assert.deepEqual(p(a),ref("compose."+wire));
  assert.deepEqual(p(a).families.compose.Project.creates.Log,p(a).families.create.Log);
 }
});
test("actual public read budget and patch bound change projection digest; ID wire changes digest",()=>{
 assert.notEqual(ref("variant-public.decimal").semanticDigest,r.semanticDigest);
 assert.equal(ref("variant-public.decimal").families.read.Item.budget.rows,31);
 assert.deepEqual(ref("variant-public.decimal").families.apply["Item.edit"].patch.title.range,[1,80]);
 assert.notEqual(ref("catalog-operation.safe").semanticDigest,r.semanticDigest);
});
test("actual public common type constraints are canonical not TS string copying",()=>{
 const o=ref("sdk-semantics.decimal").families;
 assert.deepEqual(o.apply["Account.deposit"].input.amount,{nullable:false,precision:12,scale:2,type:"Decimal"});
 assert.deepEqual(o.apply["Account.rename"].patch.label,{nullable:false,range:[1,20],type:"Text"});
 assert.deepEqual(o.apply["Product.take"].input.qty.range,[1,100]);
 assert.deepEqual(o.create.Account.fields.owner,{nullable:false,type:"Ref"});
 assert.deepEqual(o.create.Account.optional,["memo"]);
 assert.equal(o.read.Account.fields.id.type,"Uuid");
 assert.deepEqual(o.create.Account.fields.balance,{nullable:false,precision:12,scale:2,type:"Decimal"});
});
test("discarded author/private metadata cannot leak or perturb output",()=>{
 const c=clone(b),secret="PRIVATE_CANARY_DO_NOT_EXPOSE";
 c.executionDigest=secret;c.contractFingerprint=secret;c.readOnlyContractFingerprint=secret;
 c.operations.secret={implementation:secret,dependencies:{credential:secret},access:[secret]};
 c.extensions=[{name:secret}];c.writeExtensionDescriptors={secret:{access:[secret]}};
 c.runtime={serviceScope:secret,grants:[secret],secret:secret};
 c.read.Item.report={definition:{predicate:secret,source:secret}};
 c.readDescriptors.Item.report={definition:{private:secret}};
 c.createContractDescriptors.Item.fields.owner.tsType=secret;
 c.createContractDescriptors.Item.fields.owner.range=[99,99];c.readDescriptors.Item.fields.title.range=[1,9];
 c.composeContractDescriptors.Item.sources={private:secret};
 c.composeContractDescriptors.Item.constants=[secret];
 c.composeContractDescriptors.Item.transitions.push("InternalSecretCanary");
 c.composeContractDescriptors.Item.creates.PrivateTarget={private:secret};
 c.read.Item.filter.push("privateSecret.eq");c.read.Item.sort.push("privateSecret");
 assert.deepEqual(p(c),r);assert.ok(!js(p(c)).includes(secret));
});
const fail=mutate=>{const c=clone(b);mutate(c);assert.throws(()=>p(c),{name:"TypeError",message:"Invalid or unsupported local definition catalog for direct reference"});};
test("reject unsupported version/scope/runtime input",()=>{
 for(const mut of [c=>c.catalogVersion="future",c=>c.scope="runtime",c=>c.authorization="granted",c=>c.deploymentChecked=true,c=>c.idWire="legacy"])fail(mut);
});
test("reject injected private field outside declared select, hidden action outside declared apply, mismatched family",()=>{
 fail(c=>c.readDescriptors.Item.fields.PrivateCanary={type:"Text",nullable:false});
 fail(c=>c.applyInputDescriptors["Item.privateCanary"]={input:{secret:{ty:"Text"}}});
 fail(c=>c.create.push("PrivateCanary"));
 fail(c=>c.read.Item.select.push("PrivateCanary"));
 fail(c=>delete c.aggregateContractDescriptors["Item.visibleCount"]);
 fail(c=>c.readDescriptors.Item=null);
 fail(c=>c.applyInputDescriptors["Item.edit"]=null);
 fail(c=>delete c.applyInputDescriptors["Item.edit"].patch.title.range);
});
test("reject raw unrecognized type or nonnumeric range (fixed sanitized errors)",()=>{
 fail(c=>c.applyInputDescriptors["Item.edit"].patch.title.ty="PrivateSecret/implementation/path");
 fail(c=>c.applyInputDescriptors["Item.edit"].patch.title.range=[0,"secret"]);
 fail(c=>c.applyInputDescriptors["Item.edit"].patch.title.range=[0,Number.MAX_SAFE_INTEGER+1]);
 fail(c=>c.readDescriptors.Item.fields.title.type="List<private/ref>");
 fail(c=>c.readDescriptors.Item.fields.title.nullable="Secret");
});
test("no implicit getter execution, cycles, symbols or non-JSON",()=>{
 const c=clone(b);let invoked=false;Object.defineProperty(c,"danger",{enumerable:true,get(){invoked=true;throw Error("secret");}});assert.throws(()=>p(c),TypeError);assert.equal(invoked,false);
 const d=clone(b);d.cycle=d;assert.throws(()=>p(d),TypeError);
 const e=clone(b);e[Symbol("secret")]=1;assert.throws(()=>p(e),TypeError);
 const f=clone(b);f.nonJson=undefined;assert.throws(()=>p(f),TypeError);
});
test("projection does not mutate author catalog and key-order changes do not alter semantic digest",()=>{
 const c=clone(b),before=js(c),x=p(c);assert.equal(js(c),before);const reverse=o=>Array.isArray(o)?o.map(reverse):o&&typeof o==="object"?Object.fromEntries(Object.entries(o).reverse().map(([k,v])=>[k,reverse(v)])):o;
 assert.deepEqual(p(reverse(c)),x);
});
