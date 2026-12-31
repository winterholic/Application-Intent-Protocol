// Run the exact public neutral authoring recipe, not copied snippets.
import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {mkdtempSync,readFileSync,rmSync,symlinkSync,writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join,resolve} from 'node:path';
import {test} from 'node:test';
const root=resolve(import.meta.dirname,'../..');
const binary=resolve(process.env.AIP_BIN || resolve(root,process.env.CARGO_TARGET_DIR||'target','debug/aip'));
const doc=readFileSync(join(root,'product/examples/parcel-authoring/README.md'),'utf8');
const blocks=[...doc.matchAll(/^```(\w+)\r?\n([\s\S]*?)^```$/gm)].map(x=>({lang:x[1],source:x[2]}));
assert.deepEqual(blocks.map(x=>x.lang),['aip','ts','sh','sh','json','json','json']);
const original=Object.fromEntries(['PATH','HOME','TMPDIR','LANG'].filter(k=>process.env[k]!==undefined).map(k=>[k,process.env[k]]));
function run(cmd,args,cwd,env,expected=0){
 const r=spawnSync(cmd,args,{cwd,env,encoding:'utf8',timeout:30000,maxBuffer:4*1024*1024});
 assert.ifError(r.error);assert.equal(r.signal,null);assert.equal(r.status,expected,r.stderr||r.stdout);return r;
}
function identical(diff){
 assert.equal(diff.ok,true);assert.equal(diff.executionChanged,false);assert.equal(diff.contractChanged,false);assert.equal(diff.impact,'identical-definition');
 assert.deepEqual(diff.before,diff.after);assert.equal(diff.compatibilityAssessed,false);assert.equal(diff.deploymentChecked,false);
 for(const scope of ['allExtensions','readOnly']){
  const value=diff.canonicalContract[scope];assert.equal(value.agreement,'identical');assert.equal(value.canonical.changed,false);assert.equal(value.legacy.changed,false);assert.deepEqual(value.changes,[]);
 }
}
for(const wire of ['decimal','safe']) test(`published five authoring forms, patch and compose (${wire})`,()=>{
 const dir=mkdtempSync(join(tmpdir(),'aip-parcel-doc-'));const env={...original,PATH:`${dir}:${original.PATH||''}`};
 try{
  symlinkSync(binary,join(dir,'aip'));
  writeFileSync(join(dir,'parcel.aip'),blocks[0].source);writeFileSync(join(dir,'parcel.h.ts'),blocks[1].source);
  const shell=run('sh',['-eu','-c',blocks[2].source.replaceAll('--wire decimal',`--wire ${wire}`)],dir,env);
  const receipts=shell.stdout.trim().split('\n').map(JSON.parse);assert.equal(receipts.length,10);
  for(let i=0;i<5;i++){assert.equal(receipts[i*2].ok,true);identical(receipts[i*2+1]);assert.equal(receipts[i*2].executionDigest,receipts[0].executionDigest);}
  const forms=['aip','e.ts','e.py','h.ts','h.py'];
  const generated={};
  for(const form of forms)for(const [lang,ext] of [['ts','ts'],['python','py']]){
   const output=`binding-${form}.${ext}`;
   const r=JSON.parse(run(binary,['service','gen',`parcel.${form}`,'--wire',wire,'--lang',lang,'--out',output],dir,env).stdout);
   assert.equal(r.ok,true);const bytes=readFileSync(join(dir,output));assert.ok(bytes.length>100);
   if(generated[lang])assert.deepEqual(bytes,generated[lang]);else generated[lang]=bytes;
  }
  // Execute the exact documented SDK generation block and clean its own output.
  const docSdk=blocks[3].source.replace('out=$(mktemp -d)','out="$PWD/doc-sdk"; mkdir "$out"').replaceAll('--wire decimal',`--wire ${wire}`);
  const sdk=run('sh',['-eu','-c',docSdk],dir,env);assert.equal(sdk.stdout.trim().split('\n').map(JSON.parse).length,2);
  assert.deepEqual(readFileSync(join(dir,'doc-sdk/parcel.ts')),generated.ts);assert.deepEqual(readFileSync(join(dir,'doc-sdk/parcel.py')),generated.python);
  const request=join(dir,'request.json');const patch=JSON.parse(blocks[4].source),compose=JSON.parse(blocks[5].source);
  const bundle=JSON.parse(blocks[6].source);
  if(wire==='safe'){for(const body of [patch,bundle.atomic[0]]) body.target.ids=body.target.ids.map(Number); for(const body of [compose,bundle.atomic[1]])body.targets.ids=body.targets.ids.map(Number);}
  for(const [body,kind,max] of [[patch,'apply',1],[compose,'compose',2],[bundle,'atomic',3]]){
   writeFileSync(request,JSON.stringify(body));const r=JSON.parse(run(binary,['service','explain-write','parcel.aip','--wire',wire,'--request',request],dir,env).stdout);
   assert.equal(r.ok,true);assert.equal(r.executed,false);assert.equal(r.plan.effectsObserved,false);assert.equal(r.plan.kind,kind);assert.equal(r.plan.targetRowUpperBound,max);
  }
 }finally{rmSync(dir,{recursive:true,force:true});}
});
