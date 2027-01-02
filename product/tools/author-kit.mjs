#!/usr/bin/env node
// Offline author workspace: run the existing compiler, never a second DSL,
// planner, SDK generator, service, provider, or application execution.
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { lstatSync, mkdirSync, readFileSync, realpathSync, writeFileSync } from "node:fs";
import { basename, dirname, isAbsolute, join, relative, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { parseUniqueJsonInput } from "./app-manifest.mjs";

const VERSION = "aip-author-kit/1";
const REQUEST_VERSION = "aip-author-kit-requests/1";
const REPAIR_VERSION = "aip-author-kit-repair-guide/1";
const MAX_REPAIR_RECORDS = 256;
const MAX_REPAIR_CODES = 32;
const MAX_INPUT = 1024 * 1024;
const MAX_REPORT = 16 * 1024 * 1024;
const WIRES = {decimal:"decimal-string-v13",safe:"safe-number-v13"};
const HELPERS = {
  aggregate:{flag:"--aggregate-requests",report:"aggregate-requests",versionKey:"aggregateSidecarVersion",version:"aip-aggregate-sidecar/1",langs:["ts","python"]},
  write:{flag:"--write-requests",report:"write-requests",versionKey:"writeSidecarVersion",version:"aip-ordinary-write-sidecar/1",langs:["ts","python"]},
  compose:{flag:"--compose-requests",versionKey:"composeSidecarVersion",version:"aip-compose-request-sidecar/1",langs:["ts","python"]},
  window:{flag:"--window-requests",versionKey:"windowSidecarVersion",version:"aip-window-request-sidecar/1",langs:["python"]},
};
const hash = bytes => createHash("sha256").update(bytes).digest("hex");
const object = value => value !== null && typeof value === "object" && !Array.isArray(value);
const digest = value => typeof value === "string" && /^[a-f0-9]{64}$/u.test(value);
const code = value => typeof value === "string" && /^[A-Z][A-Z0-9_.-]{0,127}$/u.test(value);
const name = value => typeof value === "string" && /^[a-z][a-z0-9-]{0,63}$/u.test(value);
const declaredName = value => typeof value === "string" && /^[A-Za-z_][A-Za-z0-9_.]{0,255}$/u.test(value);
const env = Object.fromEntries(["PATH","HOME","TMPDIR","LANG"].filter(k => process.env[k] !== undefined).map(k => [k,process.env[k]]));

class KitError extends Error {
  constructor(code, stage, message) {
    super(message);
    this.code = code;
    this.stage = stage;
  }
}
const fail = (code, stage, message) => { throw new KitError(code,stage,message); };

function usage() {
  return "Usage: node product/tools/author-kit.mjs DEFINITION --out NEW_DIRECTORY [--wire decimal|safe] [--helpers aggregate,write,compose,window] [--requests CASES.json] [--aip PATH] [--sdk-import NPM_PACKAGE] [--repair-guide]";
}

function parseArgs(args) {
  if (!args.length || args[0].startsWith("-")) fail("BAD_ARGS","arguments",usage());
  const options = {definition:resolve(args[0]),wire:"decimal",helpers:[],binary:process.env.AIP_BIN || "aip"};
  const used = new Set();
  const flags = new Set(["--out","--wire","--helpers","--requests","--aip","--sdk-import"]);
  for (let i=1;i<args.length;) {
    const flag=args[i++];
    if (flag==="--repair-guide") {
      if (used.has(flag)) fail("BAD_ARGS","arguments",usage());
      used.add(flag); options.repairGuide=true; continue;
    }
    const value=args[i++];
    if (!flags.has(flag) || used.has(flag) || typeof value !== "string" || !value.trim() || value.startsWith("--")) fail("BAD_ARGS","arguments",usage());
    used.add(flag);
    if (flag==="--out") options.out=resolve(value);
    if (flag==="--wire") options.wire=value;
    if (flag==="--requests") options.requests=resolve(value);
    if (flag==="--aip") options.binary=resolve(value);
    if (flag==="--sdk-import") options.sdkImport=value;
    if (flag==="--helpers") options.helpers=value.split(",");
  }
  if (options.sdkImport!==undefined && /^(?:@[a-z0-9][a-z0-9._~-]*\/[a-z0-9][a-z0-9._~-]*|[a-z0-9][a-z0-9._~-]*)$/u.exec(options.sdkImport)?.[0]!==options.sdkImport) fail("BAD_ARGS","arguments",usage());
  if (!options.out || !Object.hasOwn(WIRES,options.wire) || new Set(options.helpers).size!==options.helpers.length ||
      options.helpers.some(item=>!Object.hasOwn(HELPERS,item))) fail("BAD_ARGS","arguments",usage());
  // Explicit AIP_BIN may be PATH name or relative path; pin relative paths to
  // this invocation, never interpret a shell command.
  if (options.binary.includes("/") || options.binary.includes("\\")) options.binary=resolve(options.binary);
  return options;
}

function fileBytes(path, max, stage) {
  try {
    const info=lstatSync(path);
    if (!info.isFile() || info.size<1 || info.size>max) fail("INPUT_FILE",stage,"Expected a nonempty regular input within the size bound");
    const bytes=readFileSync(path);
    if (!bytes.length || bytes.length>max) fail("INPUT_FILE",stage,"Input exceeds size bound");
    return bytes;
  } catch(error) {
    if (error instanceof KitError) throw error;
    fail("INPUT_FILE",stage,"Cannot read the specified regular input");
  }
}

function parseJson(bytes, stage) {
  try { return parseUniqueJsonInput(bytes).value; }
  catch { fail("BAD_JSON",stage,"Expected unique-key UTF-8 JSON"); }
}

function requestCases(path) {
  if (!path) return [];
  const doc=parseJson(fileBytes(path,MAX_INPUT,"requests"),"requests");
  if (!object(doc) || Object.keys(doc).sort().join(",")!=="cases,version" || doc.version!==REQUEST_VERSION ||
      !Array.isArray(doc.cases) || doc.cases.length<1 || doc.cases.length>32) fail("BAD_REQUESTS","requests","Expected 1–32 cases in the versioned request manifest");
  const root=realpathSync(dirname(path));
  const names=new Set();
  return doc.cases.map(entry=>{
    if (!object(entry) || !name(entry.name) || names.has(entry.name) || !["read","write","operation","extension"].includes(entry.kind) ||
        typeof entry.file!=="string" || !entry.file || isAbsolute(entry.file) || entry.file.includes("\\") ||
        entry.file.split("/").some(part=>!part || part==="." || part==="..")) fail("BAD_REQUESTS","requests","Invalid case name, kind or relative input path");
    names.add(entry.name);
    const allowed=["name","kind","file",...(entry.kind==="read"?["now"]:["operation","extension"].includes(entry.kind)?["member"]:[])];
    if (Object.keys(entry).some(key=>!allowed.includes(key)) ||
        (entry.kind==="read" && (typeof entry.now!=="string" || !entry.now.trim() || entry.now.length>64)) ||
        (["operation","extension"].includes(entry.kind) && !declaredName(entry.member))) fail("BAD_REQUESTS","requests","Case kind has missing or unknown fields");
    const file=resolve(root,entry.file);
    let actual;
    try { actual=realpathSync(file); } catch { fail("INPUT_FILE","requests","Cannot read case input"); }
    const rel=relative(root,actual);
    if (!rel || rel===".." || rel.startsWith(".."+sep) || isAbsolute(rel)) fail("INPUT_FILE","requests","Case input is outside the manifest directory");
    const bytes=fileBytes(file,MAX_INPUT,"requests");
    // The request JSON is deliberately passed as exact bytes, not parsed and
    // reserialized in JavaScript (which can change number lexemes and precision).
    return {...entry,bytes,sha256:hash(bytes)};
  });
}

function compiler(binary, args, stage, input, noteRefusal) {
  const result=spawnSync(binary,["service",...args],{env,cwd:process.cwd(),input,timeout:90_000,maxBuffer:MAX_REPORT});
  if (result.error || result.signal || result.status!==0) {
    let refusal;
    try { refusal=parseUniqueJsonInput(result.stderr?.length?result.stderr:result.stdout).value; } catch {}
    // Never echo subprocess output, source text, request data or unknown errors.
    // Author can run the existing exact CLI stage for full local diagnostics.
    const knownCode=code(refusal?.code)?refusal.code:"COMMAND_FAILED";
    if (noteRefusal) noteRefusal(stage,knownCode,refusal);
    fail(knownCode,stage,"Local compiler command failed; run its existing CLI stage for detailed diagnostics");
  }
  if (result.stderr.length) fail("COMMAND_OUTPUT",stage,"Unexpected compiler stderr");
  const report=parseJson(result.stdout,stage);
  if (!object(report) || report.ok!==true) fail("COMMAND_OUTPUT",stage,"Compiler did not return a successful object report");
  return {report,bytes:result.stdout};
}

// Only compiler-issued codes and numeric source positions are carried from
// a failure. Never retain refusal messages, help, reason, scope, input or raw
// stderr. Explanations are exact matching entries of the selected compiler's
// existing static registry, not generated repair text or retry authorization.
function repairProjection(binary, checkSource) {
  const records=[];
  let truncated=false, malformed=false;
  const position=value=>Number.isSafeInteger(value) && value>0 && value<=0x7fffffff;
  const record=(stage,kind,key,item)=>{
    if (!code(key)) { malformed=true; return; }
    if (records.length>=MAX_REPAIR_RECORDS) { truncated=true; return; }
    const row={stage,kind,code:key};
    if (kind==="definition-error" && typeof item?.located!=="boolean") malformed=true;
    const hasPosition=item?.line!==undefined || item?.column!==undefined;
    if (item?.located!==false && position(item?.line) && position(item?.column)) {
      row.line=item.line; row.column=item.column;
    } else if (item?.located===true || (kind==="advisory" && hasPosition)) {
      malformed=true;
    }
    records.push(row);
  };
  const capture=(stage,kind,items)=>{
    if (!Array.isArray(items) || (kind==="definition-error" && items.length===0)) {
      malformed=true; return;
    }
    for (const item of items) {
      if (records.length>=MAX_REPAIR_RECORDS) { truncated=true; break; }
      if (object(item)) record(stage,kind,item.code,item);
      else malformed=true;
    }
  };
  const refusal=(stage,key,body)=>{
    record(stage,"refusal",key);
    if (body?.code==="DEF.INVALID_DEFINITION") capture(stage,"definition-error",body.diagnostics);
  };
  const advisory=(stage,body)=>capture(stage,"advisory",body.advisories);
  const registryEntry=key=>{
    // The CLI accepts some old aliases. Do not silently reinterpret the
    // observed code or borrow another area's advice.
    const result=spawnSync(binary,["explain-code",key,"--json"],{
      env,cwd:process.cwd(),timeout:5_000,killSignal:"SIGKILL",maxBuffer:64*1024,
    });
    if (result.error || result.signal || result.status!==0 || result.stderr.length) return {code:key,status:"unavailable"};
    let entry;
    try { entry=parseUniqueJsonInput(result.stdout).value; } catch { return {code:key,status:"unavailable"}; }
    if (!object(entry) || entry.code!==key || Object.hasOwn(entry,"renamedFrom") ||
        !["def","wire","client","operator"].includes(entry.area) || typeof entry.explain!=="string" || typeof entry.fix!=="string") {
      return {code:key,status:"unavailable"};
    }
    // Explicit projection of existing static registry fields. No example,
    // arbitrary JSON, application-specific messages or unknown metadata.
    const guidance={code:entry.code,area:entry.area,explain:entry.explain,fix:entry.fix};
    for (const field of ["kind","title","class","retry"]) {
      if (typeof entry[field]==="string") guidance[field]=entry[field];
    }
    return {code:key,status:"registered",guidance};
  };
  const finish=errors=>{
    // Include kit-level errors (e.g. output/contract mismatch) even when the
    // compiler did not issue a refusal. The registry never invents advice.
    for (const error of errors) {
      if (!records.some(row=>row.stage===error.stage && row.kind==="refusal" && row.code===error.code)) record(error.stage,"refusal",error.code);
    }
    const keys=[...new Set(records.map(row=>row.code))].sort();
    if (keys.length>MAX_REPAIR_CODES) truncated=true;
    const entries=[];
    const deadline=performance.now()+30_000;
    for (const key of keys) {
      if (entries.length>=MAX_REPAIR_CODES || performance.now()>=deadline) { truncated=true; break; }
      checkSource("repair-guide");
      entries.push(registryEntry(key));
      checkSource("repair-guide");
    }
    return {
      version:REPAIR_VERSION,scope:"local-definition",complete:!truncated && !malformed && entries.every(entry=>entry.status==="registered"),
      truncated,malformed,executed:false,authorizationChecked:false,deploymentChecked:false,adapterChecked:false,
      registryGuidanceOnly:true,records,entries,
    };
  };
  return {refusal,advisory,finish};
}

function buildAuthorKit(options) {
  const source=fileBytes(options.definition,MAX_REPORT,"definition");
  const sourceSha=hash(source);
  const cases=requestCases(options.requests);
  try { mkdirSync(options.out); }
  catch { fail("OUTPUT_EXISTS","output","Output must be a new directory beneath an existing parent"); }
  for (const folder of ["reports","ts","python","requests"]) mkdirSync(join(options.out,folder));
  const index={
    version:VERSION,ok:false,scope:"local-definition",wire:options.wire,idWire:WIRES[options.wire],
    source:{name:basename(options.definition),sha256:sourceSha},
    executed:false,authorizationChecked:false,deploymentChecked:false,adapterChecked:false,costMeasured:false,
    helpers:[...options.helpers],artifacts:[],requests:[],errors:[],
  };
  const checkSource=stage=>{
    if (hash(fileBytes(options.definition,MAX_REPORT,stage))!==sourceSha) fail("SOURCE_CHANGED",stage,"Definition changed during kit creation; create a new kit");
  };
  const add=(path,bytes,kind)=>{
    writeFileSync(join(options.out,path),bytes,{flag:"wx"});
    index.artifacts.push({path,kind,bytes:bytes.length,sha256:hash(bytes)});
  };
  const repair=options.repairGuide?repairProjection(options.binary,checkSource):null;
  const run=(stage,args,input)=>{
    checkSource(stage);
    const result=compiler(options.binary,args,stage,input,repair?.refusal);
    checkSource(stage);
    return result;
  };
  const report=(stage,args,validate,input)=>{
    const result=run(stage,args,input);
    validate(result.report);
    add("reports/"+stage+".json",result.bytes,"compiler-report");
    return result.report;
  };
  const expect=(condition,stage)=>{ if (!condition) fail("REPORT_MISMATCH",stage,"Compiler reports disagree on the selected definition or contract"); };
  const same=(r,stage,withDigest=true)=>{
    expect(r.idWire===index.idWire && r.contractFingerprint===index.contractFingerprint &&
      (!withDigest || r.executionDigest===index.executionDigest),stage);
  };
  const offline=(r,stage)=>expect(["executed","authorizationChecked","deploymentChecked","adapterChecked"].every(k=>r[k]===false),stage);
  const common=["--wire",options.wire];
  try {
    const check=report("check",["check",options.definition],r=>expect(digest(r.executionDigest),"check"));
    index.executionDigest=check.executionDigest;
    repair?.advisory("check",check);
    const catalog=report("catalog",["catalog",options.definition,...common],r=>expect(
      r.executionDigest===index.executionDigest && r.idWire===index.idWire && digest(r.contractFingerprint) &&
      digest(r.readOnlyContractFingerprint) && r.availabilityScope==="declared-only" && r.deploymentChecked===false,"catalog"));
    index.contractFingerprint=catalog.contractFingerprint;
    index.readOnlyContractFingerprint=catalog.readOnlyContractFingerprint;
    report("public",["catalog",options.definition,...common,"--public"],r=>{
      same(r,"public",false); expect(r.scope==="local-definition" && r.catalogVersion==="aip-public-catalog/1" &&
        object(r.declarations) && r.declarations.idWire===index.idWire,"public");
    });
    report("canonical",["catalog",options.definition,...common,"--canonical"],r=>expect(
      r.executionDigest===index.executionDigest && r.idWire===index.idWire && r.scope==="local-definition" &&
      r.deploymentChecked===false && r.pinnedFingerprint==="legacy" &&
      r.legacyFingerprints?.["all-extensions"]===index.contractFingerprint &&
      r.legacyFingerprints?.extensions===index.readOnlyContractFingerprint &&
      digest(r.canonicalFingerprints?.["all-extensions"]),"canonical"));

    const generate=(lang,stem,helper)=>{
      const stage="gen-"+lang+"-"+stem;
      const path=lang+"/"+stem+(lang==="ts"?".ts":".py");
      const extra=[...(helper?[helper.flag,"--binding-import",lang==="ts"?"./binding.ts":"binding"]:[]),
        ...(lang==="ts" && options.sdkImport!==undefined?["--sdk-import",options.sdkImport]:[])];
      const output=run(stage,["gen",options.definition,...common,"--lang",lang,"--out",join(options.out,path),...extra]);
      const r=output.report;
      expect(r.fingerprint===index.contractFingerprint && r.idWire===index.idWire &&
        (!helper || (r.scope==="local-definition" && r[helper.versionKey]===helper.version)),stage);
      const bytes=fileBytes(join(options.out,path),MAX_REPORT,stage);
      index.artifacts.push({path,kind:"generated-binding",bytes:bytes.length,sha256:hash(bytes)});
      add("reports/"+stage+".json",output.bytes,"compiler-report");
    };
    for (const lang of ["ts","python"]) generate(lang,"binding");
    // Optional helper modes are explicit. A refused selected mode is an
    // incomplete kit; unrelated ordinary cases can still be inspected.
    for (const item of options.helpers) {
      const helper=HELPERS[item];
      try {
        if (helper.report) report(helper.report,["catalog",options.definition,...common,helper.flag],r=>{
          same(r,helper.report); offline(r,helper.report);
          expect(r.scope==="local-definition" && r.availabilityScope==="declared-only",helper.report);
        });
        for (const lang of helper.langs) generate(lang,item+"_requests",helper);
      } catch(error) {
        if (!(error instanceof KitError) || error.code==="SOURCE_CHANGED") throw error;
        index.errors.push({stage:error.stage,code:error.code});
      }
    }
    for (const entry of cases) {
      const stage="explain-"+entry.name;
      const member=["operation","extension"].includes(entry.kind);
      const args=["explain-"+entry.kind,options.definition,...common,...(member?["--name",entry.member,"--input-stdin"]:["--request-stdin"]),...(entry.kind==="read"?["--now",entry.now]:[])];
      const receipt={name:entry.name,kind:entry.kind,inputSha256:entry.sha256,outcome:"FAIL"};
      if (member) receipt.member=entry.member;
      try {
        const {report:r,bytes}=run(stage,args,entry.bytes);
        same(r,stage);offline(r,stage);
        expect(r.costMeasured===false && (!member || (r.name===entry.member && r.inputValidated===true)) &&
          (entry.kind!=="write" || r.structuralPreflightPassed===true),stage);
        add("requests/"+entry.name+".json",bytes,"request-plan");
        receipt.outcome="PASS";
        receipt.report="requests/"+entry.name+".json";
      } catch(error) {
        if (!(error instanceof KitError) || error.code==="SOURCE_CHANGED") throw error;
        receipt.code=error.code;
        index.errors.push({stage:error.stage,code:error.code});
      }
      index.requests.push(receipt);
    }
    checkSource("complete");
    index.ok=index.errors.length===0;
  } catch(error) {
    if (!(error instanceof KitError)) throw error;
    index.errors.push({stage:error.stage,code:error.code});
  }
  if (repair) {
    try {
      const guide=repair.finish(index.errors);
      checkSource("repair-guide");
      add("repair-guide.json",Buffer.from(JSON.stringify(guide,null,2)+"\n"),"repair-guide");
      index.repairGuide={path:"repair-guide.json",complete:guide.complete};
    } catch(error) {
      if (!(error instanceof KitError)) throw error;
      index.errors.push({stage:error.stage,code:error.code});
      index.ok=false;
    }
  }
  // A generated file may exist after a failed stage, but only indexed,
  // hash-pinned artifacts are endorsed by this kit. Never overwrite inputs or
  // report a partial directory as complete.
  add("README.md",Buffer.from([
    "# AIP offline author kit","",index.ok?"Complete local author kit.":"INCOMPLETE: inspect index.json errors; do not treat this kit as complete.","",
    "Use reports/catalog.json for local names and descriptors; reports/public.json is caller-visible declarations, not permission.",
    "Use reports/canonical.json for compatibility inspection; generated bindings continue to pin the legacy contract.",
    "TypeScript: import the generated contract from ts/binding.ts and connect using the matching installed "+(options.sdkImport??"@aip/sdk")+".",
    "Python: import python/binding.py (place its directory on your module path) and use the matching installed aip_sdk.",
    "Selected request sidecars import the colocated full binding; use the generated typed request forms rather than copying metadata into app code.",
    "Request reports certify only the existing offline compiler checks. Input files are not copied. No DB, deployment, provider, authority or actual cost was checked.",
    "For failed stages or deeper diagnostics, run the existing aip service command documented in product/DEVELOPER-WORKFLOW.md.",
    ...(options.repairGuide?["repair-guide.json (when indexed) groups observed codes and source positions with the selected compiler's static registry guidance. It never approves retry or applies a repair."]:[]),
    "",""
  ].join("\n")),"author-guide");
  writeFileSync(join(options.out,"index.json"),JSON.stringify(index,null,2)+"\n",{flag:"wx"});
  return index;
}

function main(args) {
  try {
    const result=buildAuthorKit(parseArgs(args));
    console.log(JSON.stringify(result));
    process.exitCode=result.ok?0:1;
  } catch(error) {
    const result=error instanceof KitError?{ok:false,code:error.code,stage:error.stage,message:error.message}:
      {ok:false,code:"OUTPUT_IO",stage:"author-kit",message:"Author kit could not be completed"};
    console.error(JSON.stringify(result));
    process.exitCode=1;
  }
}

if (process.argv[1] && resolve(process.argv[1])===fileURLToPath(import.meta.url)) main(process.argv.slice(2));
