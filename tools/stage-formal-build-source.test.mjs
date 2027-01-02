import assert from "node:assert/strict";
import { after, test } from "node:test";
import { createHash } from "node:crypto";
import { lstat, mkdir, mkdtemp, readFile, rename, rm, symlink, writeFile } from "node:fs/promises";
import { dirname, join } from "node:path";
import { tmpdir } from "node:os";
import { fileURLToPath } from "node:url";
import { classifyInput, projectCliManifest, REQUIRED_BUILD_INPUTS, OPTIONAL_AUTHOR_BUILD_INPUTS, HISTORICAL_BUILD_INPUTS, stageBuildSource, cleanupOwnedOutput } from "./stage-formal-build-source.mjs";

const tmp=await mkdtemp(join(tmpdir(),"aip-build-source-stage-tests-"));
after(()=>rm(tmp,{recursive:true,force:true}));
const sha=bytes=>createHash("sha256").update(bytes).digest("hex");
const cliPath="crates/aip-cli/Cargo.toml";
const original=await readFile(new URL("../"+cliPath,import.meta.url));
const cli=original.toString("utf8");

test("actual full checkout registrations preserved; projection only strips exact test blocks",async()=>{
  const projection=projectCliManifest(original);
  const expectedNames=[...cli.matchAll(/^\[\[test\]\]\nname = "([^"]+)"\nrequired-features = \["[^"]+"\]\n/gmu)].map(m=>m[1]);
  assert.equal(expectedNames.length,32);
  assert.deepEqual(projection.names,expectedNames);
  assert.equal(projection.removedCount,32);
  for(const name of expectedNames){
    const target=new URL("../crates/aip-cli/tests/"+name+".rs",import.meta.url);
    assert.ok((await lstat(fileURLToPath(target))).isFile(),"original test remains: "+name);
  }
  const expected=cli.replace(/^\[\[test\]\]\nname = "[^"]+"\nrequired-features = \["[^"]+"\]\n\n*/gmu,"")
    .replace("[package]\n","[package]\nautotests = false\n");
  assert.equal(projection.bytes.toString("utf8"),expected);
  assert.equal(await readFile(new URL("../"+cliPath,import.meta.url),"utf8"),cli);
  assert.ok(expected.includes('name = "aip"') && expected.includes('path = "src/main.rs"'));
  for(const name of ["mysql","poc-runtime","external-brokers"])assert.ok(expected.includes(name+" = ["));
});

test("strict manifest projection rejects ambiguous/new test registration rather than guessing",()=>{
  const literal=Buffer.from(cli+"\n[test]\nflag = true\n\n[target.'cfg(unix)'.dependencies]\nexample = \"1\"\n");
  assert.ok(projectCliManifest(literal).bytes.toString().endsWith("[test]\nflag = true\n\n[target.'cfg(unix)'.dependencies]\nexample = \"1\"\n"));
  const marker='name = "mysql_adoption_flow"\nrequired-features = ["mysql"]';
  for(const text of [
    cli.replace(marker,marker+'\npath = "tests/custom.rs"'),
    cli.replace("[[test]]","[[ test ]]"),
    cli.replace("[[test]]",'[["test"]]'),
    cli.replace(marker,marker+'\n# unreviewed target-specific option'),
    cli.replace("[package]\n","[package]\nautotests = true\n"),
    cli.replace('name = "adapter_differential"','name = "mysql_adoption_flow"'),
    cli.replace('name = "adapter_differential"','name = "unknown_target"'),
    cli.replace(marker,marker.replace('mysql"]','poc-runtime"]')),
    cli.replace('[[test]]\n'+marker+'\n\n',''),
    cli+'\n[[test]]\nname = "unknown_target"\nrequired-features = ["mysql"]\n',
  ])assert.throws(()=>projectCliManifest(Buffer.from(text)),/CLI/);
});

let n=0;
async function fixture({history=false,authorTools=false}={}){
  const base=join(tmp,String(++n));
  const root=join(base,"source"),out=join(base,"staged"),manifest=join(base,"SOURCE_SHA256SUMS");
  await mkdir(root,{recursive:true});
  // Synthetic bytes exercise the staging tool, NOT Cargo or a real source
  // closure. The actual integration inventory/manifest is tested above.
  const files=new Map(REQUIRED_BUILD_INPUTS.map(name=>[name,Buffer.from("fixture bytes: "+name+"\n")]));
  files.set(cliPath,original);
  if(authorTools)for(const name of OPTIONAL_AUTHOR_BUILD_INPUTS)files.set(name,Buffer.from("author tool input: "+name+"\n"));
  if(history)for(const name of HISTORICAL_BUILD_INPUTS)files.set(name,Buffer.from("historical fixture source: "+name+"\n"));
  for(const [name,bytes] of files){
    const path=join(root,name);await mkdir(dirname(path),{recursive:true});await writeFile(path,bytes);
  }
  const rows=[...files].map(([name,bytes])=>sha(bytes)+"  "+name);
  async function setManifest(lines=rows){
    const content=lines.join("\n")+"\n";await writeFile(manifest,content);
    return {root,manifest,expectedSha256:sha(content),out,formalOnly:true};
  }
  return {root,out,manifest,files,rows,setManifest,options:await setManifest()};
}

async function missing(path){await assert.rejects(lstat(path),{code:"ENOENT"});}

for(const history of [false,true])for(const authorTools of [false,true])test("fully verified input stage; history="+history+" authorTools="+authorTools,async()=>{
  const f=await fixture({history,authorTools});
  const result=await stageBuildSource(f.options);
  const selected=[...f.files].filter(([name])=>classifyInput(name)==="formal");
  assert.equal(result.stagedSourceFiles,selected.length);
  assert.equal(result.excludedHistoricalRows,history?112:0);
  if(authorTools)for(const name of OPTIONAL_AUTHOR_BUILD_INPUTS)assert.deepEqual(await readFile(join(f.out,name)),f.files.get(name));
  assert.equal(result.cliManifest.removedExplicitTestTargets,32);
  assert.equal(result.cliManifest.originalSha256,sha(original));
  assert.equal(result.cliManifest.projectedSha256,sha(projectCliManifest(original).bytes));
  assert.equal(result.cargoLockSha256,sha(f.files.get("Cargo.lock")));
  for(const [name,bytes] of selected){
    assert.deepEqual(await readFile(join(f.out,name)),name===cliPath?projectCliManifest(original).bytes:bytes);
    assert.deepEqual(await readFile(join(f.root,name)),bytes,"source is never written");
  }
  await missing(join(f.out,"crates/aip-cli/tests"));
  await missing(join(f.out,"spikes"));
  const staged=await readFile(join(f.out,"BUILD_SOURCE_SHA256SUMS"));
  assert.equal(sha(staged),result.stagedBuildInputsSha256);
  const originalRows=await readFile(join(f.out,"ORIGINAL_FORMAL_SOURCE_SHA256SUMS"));
  assert.equal(sha(originalRows),result.originalFormalInputsSha256);
  assert.ok(originalRows.toString().includes(sha(original)+"  "+cliPath));
  assert.ok(staged.toString().includes(result.cliManifest.projectedSha256+"  "+cliPath));
  assert.ok(!originalRows.toString().includes("spikes/"));
  assert.deepEqual(JSON.parse(await readFile(join(f.out,"SOURCE_PROJECTION.json"),"utf8")),result);
});

test("tampered input or manifest cannot create staging output incl omitted historical rows",async()=>{
  const f=await fixture({history:true});
  await assert.rejects(stageBuildSource({...f.options,expectedSha256:"0".repeat(64)}),/manifest digest mismatch/);
  await missing(f.out);
  const omitted=HISTORICAL_BUILD_INPUTS[2];
  await writeFile(join(f.root,omitted),"tampered");
  await assert.rejects(stageBuildSource(f.options),/source digest mismatch/);
  await missing(f.out);
  await writeFile(join(f.root,omitted),f.files.get(omitted));
  await writeFile(join(f.root,"Cargo.lock"),"changed");
  await assert.rejects(stageBuildSource(f.options),/source digest mismatch/);
  await missing(f.out);
});

test("reject missing required input, unsupported paths, traversal, and partial historical group without stage",async()=>{
  const f=await fixture();
  const extra=sha("extra")+"  ";
  for(const name of ["../secret", "/private/file", "crates/aip-cli/tests/ariari_e2e.rs",
    "porting/facereview/secret.json",".cargo/credentials.toml","crates/aip-cli/src/target/generated.rs","product/tools/private-key.json", "crates/aip-cli/src/credentials.json",
    "crates/aip-cli/src/.env.json", "product/sdk/private-token.json", "spikes/spike-v6-transport/client/unreviewed.ts"]){
    await assert.rejects(stageBuildSource(await f.setManifest([...f.rows,extra+name])),/unsafe source path|unsupported source inventory path/);
    await missing(f.out);
  }
  await assert.rejects(stageBuildSource(await f.setManifest(f.rows.filter(row=>!row.endsWith("  Cargo.lock")))),/required formal input missing/);
  await missing(f.out);
  await assert.rejects(stageBuildSource(await f.setManifest([...f.rows,f.rows[0]])),/duplicate source checksum path/);
  await missing(f.out);
  await assert.rejects(stageBuildSource(await f.setManifest([...f.rows,extra+OPTIONAL_AUTHOR_BUILD_INPUTS[0]])),/partial optional author-tool source group/);
  await missing(f.out);
  await assert.rejects(stageBuildSource(await f.setManifest([...f.rows,extra+HISTORICAL_BUILD_INPUTS[0]])),/partial historical compatibility group/);
  await missing(f.out);
});

test("normal file only, explicit fresh output outside input and original untouched",async()=>{
  const f=await fixture();
  const path=join(f.root,"Cargo.lock");
  const copy=join(dirname(f.root),"outside-lock");
  await writeFile(copy,f.files.get("Cargo.lock"));
  await rm(path);
  await symlink(copy,path);
  await assert.rejects(stageBuildSource(f.options),/normal non-symlink file/);
  await missing(f.out);
  await rm(path);await writeFile(path,f.files.get("Cargo.lock"));
  // A symlink in a parent directory is also refused, even if its ultimate
  // file has the exact expected bytes.
  const src=join(f.root,"crates/aip-cli/src");
  const outside=join(dirname(f.root),"outside-src");
  await mkdir(outside);await writeFile(join(outside,"main.rs"),f.files.get("crates/aip-cli/src/main.rs"));
  await rm(src,{recursive:true});await symlink(outside,src);
  await assert.rejects(stageBuildSource(f.options),/normal non-symlink file/);
  await missing(f.out);
  await rm(src);await mkdir(src);
  for(const [name,bytes] of f.files)if(name.startsWith("crates/aip-cli/src/")){
    const path=join(f.root,name);await mkdir(dirname(path),{recursive:true});await writeFile(path,bytes);
  }
  await assert.rejects(stageBuildSource({...f.options,out:join(f.root,"stage")}),/outside source root/);
  await missing(join(f.root,"stage"));
  await assert.rejects(stageBuildSource({...f.options,formalOnly:false}),/explicit --formal-only/);
  await missing(f.out);
  await mkdir(f.out);await writeFile(join(f.out,"keep"),"do not touch");
  await assert.rejects(stageBuildSource(f.options),{code:"EEXIST"});
  assert.equal(await readFile(join(f.out,"keep"),"utf8"),"do not touch");
});


test("exact audited input profiles reject missing known formal or historical rows",async()=>{
  assert.equal(REQUIRED_BUILD_INPUTS.length,400);
  assert.equal(OPTIONAL_AUTHOR_BUILD_INPUTS.length,12);
  assert.equal(HISTORICAL_BUILD_INPUTS.length,112);
  const f=await fixture({history:true,authorTools:true});
  await assert.rejects(stageBuildSource(await f.setManifest(f.rows.filter(row=>!row.endsWith("  "+HISTORICAL_BUILD_INPUTS.at(-1))))),/partial historical compatibility group/);
  await missing(f.out);
  await assert.rejects(stageBuildSource(await f.setManifest(f.rows.filter(row=>!row.endsWith("  "+REQUIRED_BUILD_INPUTS.at(-1))))),/required formal input missing/);
  await missing(f.out);
});

test("cleanup removes only the exact owned directory identity",async()=>{
  const f=await fixture();
  await mkdir(f.out,{mode:0o700});
  const identity=await lstat(f.out,{bigint:true});
  const original=join(dirname(f.out),"original-owned");
  await rename(f.out,original);
  await mkdir(f.out);await writeFile(join(f.out,"keep"),"replacement");
  await assert.rejects(cleanupOwnedOutput(f.out,identity),/identity changed/);
  assert.equal(await readFile(join(f.out,"keep"),"utf8"),"replacement");
  await rm(f.out,{recursive:true});await symlink(original,f.out);
  await assert.rejects(cleanupOwnedOutput(f.out,identity),/identity changed/);
  assert.ok((await lstat(f.out)).isSymbolicLink());
  await rm(f.out);
  await cleanupOwnedOutput(original,identity);
  await missing(original);
});
