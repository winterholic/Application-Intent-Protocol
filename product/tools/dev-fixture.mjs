#!/usr/bin/env node
// Local developer verification only. This process owns the newly created
// PostgreSQL cluster; no application config, external server or DSN is accepted.
import {spawn,spawnSync} from "node:child_process";
import {randomBytes,randomUUID} from "node:crypto";
import {mkdtemp,readFile,lstat,realpath,writeFile,rm} from "node:fs/promises";
import {tmpdir} from "node:os";
import {dirname,join,resolve} from "node:path";
import {fileURLToPath} from "node:url";
import {createServer} from "node:net";
import {request as httpRequest} from "node:http";
import {isDeepStrictEqual} from "node:util";
import {parseUniqueJsonInput} from "./app-manifest.mjs";
import {verificationArgs} from "./verification-args.mjs";
import {validListenAddress,waitForServiceStart,stopServiceProcess} from "./service-process.mjs";

const MAX_BYTES=1024*1024, VERSION="aip-dev-fixture/1";
const usage="node product/tools/dev-fixture.mjs --aip PATH --pg-bin DIRECTORY --definition FILE --fixture FILE --wire decimal|safe";
const root=dirname(fileURLToPath(import.meta.url));
const record=value=>value!==null&&typeof value==="object"&&!Array.isArray(value);
const exact=(value,keys)=>record(value)&&Object.keys(value).length===keys.length&&keys.every(key=>Object.hasOwn(value,key));
const identifier=value=>typeof value==="string"&&/^[a-z][a-z0-9_]{0,62}$/u.exec(value)?.[0]===value&&!value.startsWith("aip_");
const shortName=value=>typeof value==="string"&&/^[A-Za-z0-9][A-Za-z0-9_-]{0,63}$/u.exec(value)?.[0]===value;
const actorId=value=>typeof value==="string"&&(/^[1-9][0-9]{0,18}$/u.exec(value)?.[0]===value||/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/u.exec(value)?.[0]===value);
const scalar=value=>value===null||typeof value==="boolean"||
  (typeof value==="number"&&Number.isSafeInteger(value))||
  (typeof value==="string"&&value.length<=4096&&!value.includes("\0"));
const env=Object.fromEntries(["PATH","HOME","TMPDIR","LANG","LD_LIBRARY_PATH"].filter(k=>process.env[k]!==undefined).map(k=>[k,process.env[k]]));
class FixtureFailure extends Error {
  constructor(stage,code){super(code);this.stage=stage;this.code=code;}
}
const fail=(stage,code)=>{throw new FixtureFailure(stage,code);};
let cancelled=false;
const checkpoint=()=>{if(cancelled)fail("lifecycle","CANCELLED");};

function validate(input){
  if(!exact(input,["version","seed","principals","cases"])||input.version!==VERSION||
      !Array.isArray(input.seed)||input.seed.length>64||
      !Array.isArray(input.principals)||input.principals.length<1||input.principals.length>16||
      !Array.isArray(input.cases)||input.cases.length<1||input.cases.length>64) fail("fixture","BAD_FIXTURE");
  for(const entry of input.seed){
    if(!exact(entry,["table","row"])||!identifier(entry.table)||!record(entry.row)||
       Object.keys(entry.row).length<1||Object.keys(entry.row).length>64||
       !Object.entries(entry.row).every(([k,v])=>identifier(k)&&scalar(v)))fail("fixture","BAD_SEED");
  }
  const subjects=new Set();
  for(const entry of input.principals){
    if(!exact(entry,["subject","actor"])||!shortName(entry.subject)||!actorId(entry.actor)||subjects.has(entry.subject))fail("fixture","BAD_PRINCIPAL");
    subjects.add(entry.subject);
  }
  const names=new Set();
  for(const entry of input.cases){
    if(!exact(entry,["name","subject","route","body","expect"])||!shortName(entry.name)||names.has(entry.name)||
      !subjects.has(entry.subject)||!["read","apply"].includes(entry.route)||
      (entry.route==="read"?!exact(entry.body,["query"])||!record(entry.body.query):
       !exact(entry.body,["key","request"])||!shortName(entry.body.key)||!record(entry.body.request))||
      !exact(entry.expect,["status","body"])||!Number.isInteger(entry.expect.status)||entry.expect.status<200||entry.expect.status>599||
      !record(entry.expect.body)||Object.keys(entry.expect.body).length===0||typeof entry.expect.body.ok!=="boolean")fail("fixture","BAD_CASE");
    names.add(entry.name);
  }
  return input;
}

function fixtureJson(data){
  const {value:input,text}=parseUniqueJsonInput(data);
  // Grammar and unique keys are established by the existing parser. Avoid
  // silent rounding of fixture values before they are seeded or sent.
  for(const token of text.matchAll(/"(?:\\.|[^"\\])*"|(-?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?)/gu)){
    const number=token[1];
    if(number===undefined)continue;
    if(number.length>17||!/^-?(?:0|[1-9][0-9]*)$/u.test(number)||number==="-0"||
       BigInt(number)>9007199254740991n||BigInt(number)<-9007199254740991n)fail("fixture","BAD_NUMBER");
  }
  const pending=[[input,0]];
  let count=0;
  while(pending.length){
    const [value,depth]=pending.pop();
    if(++count>100000||depth>64)fail("fixture","BAD_INPUT");
    if(value!==null&&typeof value==="object")for(const child of Object.values(value))pending.push([child,depth+1]);
  }
  return input;
}

async function bytes(path,stage){
  try{
    const info=await lstat(path);
    if(!info.isFile()||info.size<1||info.size>MAX_BYTES)fail(stage,"BAD_INPUT");
    const data=await readFile(path);
    if(data.length<1||data.length>MAX_BYTES)fail(stage,"BAD_INPUT");
    return data;
  }catch(e){if(e instanceof FixtureFailure)throw e;fail(stage,"BAD_INPUT");}
}
function run(program,args,stage,extraEnv={},options={}){
  checkpoint();
  const r=spawnSync(program,args,{env:{...env,...extraEnv},encoding:"utf8",timeout:options.timeout??30000,maxBuffer:MAX_BYTES,cwd:options.cwd});
  if(r.error||r.signal||r.status!==0)fail(stage,"COMMAND_FAILED");
  return r.stdout;
}
function json(program,args,stage,extraEnv={},options={}){
  let value;
  try{value=parseUniqueJsonInput(Buffer.from(run(program,args,stage,extraEnv,options))).value;}
  catch(e){if(e instanceof FixtureFailure)throw e;fail(stage,"BAD_COMMAND_OUTPUT");}
  if(value?.ok!==true)fail(stage,"COMMAND_REJECTED");
  return value;
}
async function freePort(){
  const server=createServer();
  return new Promise((accept,reject)=>{
    server.once("error",()=>reject(new FixtureFailure("postgres","PORT_UNAVAILABLE")));
    server.listen(0,"127.0.0.1",()=>{
      const port=server.address().port;
      server.close(error=>error?reject(new FixtureFailure("postgres","PORT_UNAVAILABLE")):accept(port));
    });
  });
}
const quote=name=>'"'+name+'"'; // identifiers already strictly validated
function seedSql(schema,seed){
  if(!identifier(schema.replace(/^aip_fixture_/,"fixture_")))fail("seed","BAD_SCHEMA");
  const table=quote(schema)+"."+quote(seed.table);
  const columns=Object.keys(seed.row).map(quote).join(",");
  // All caller data travels as hex UTF-8 JSON; the only SQL tokens derived
  // from the fixture are validated identifiers. PostgreSQL checks the actual
  // managed column types/defaults/constraints. No SQL or psql meta command
  // from the fixture is admitted.
  const hex=Buffer.from(JSON.stringify(seed.row),"utf8").toString("hex");
  return `INSERT INTO ${table} (${columns}) SELECT ${columns} FROM json_populate_record(NULL::${table}, convert_from(decode('${hex}','hex'),'UTF8')::json)`;
}
function expected(actual,projection){
  // Top-level body fields explicitly selected by the fixture are exact
  // JSON data snapshots. Nested objects/arrays are not partial matches.
  return record(actual)&&Object.entries(projection).every(([key,value])=>Object.hasOwn(actual,key)&&isDeepStrictEqual(actual[key],value));
}
function localRequest(port,route,token,fingerprint,body){
  return new Promise((accept,reject)=>{
    const payload=Buffer.from(JSON.stringify(body),"utf8");
    if(payload.length>MAX_BYTES){reject(new FixtureFailure("case","BAD_REQUEST"));return;}
    let done=false, timer;
    const finish=(error,value)=>{if(done)return;done=true;clearTimeout(timer);error?reject(error):accept(value);};
    const request=httpRequest({hostname:"127.0.0.1",port,path:"/"+route,method:"POST",agent:false,
      headers:{"authorization":"Bearer "+token,"content-type":"application/json","content-length":payload.length,"x-aip-contract":fingerprint}},response=>{
      if(!/^application\/json(?:\s*;|$)/iu.test(String(response.headers["content-type"]??""))){response.destroy();finish(new FixtureFailure("case","BAD_RESPONSE"));return;}
      let size=0;const chunks=[];
      response.on("data",chunk=>{
        size+=chunk.length;
        if(size>MAX_BYTES){response.destroy();finish(new FixtureFailure("case","BAD_RESPONSE"));return;}
        chunks.push(chunk);
      });
      response.on("error",()=>finish(new FixtureFailure("case","BAD_RESPONSE")));
      response.on("aborted",()=>finish(new FixtureFailure("case","BAD_RESPONSE")));
      response.on("end",()=>{
        try{finish(null,{status:response.statusCode,body:parseUniqueJsonInput(Buffer.concat(chunks)).value});}
        catch{finish(new FixtureFailure("case","BAD_RESPONSE"));}
      });
    });
    request.on("error",()=>finish(new FixtureFailure("case","REQUEST_FAILED")));
    timer=setTimeout(()=>{request.destroy();finish(new FixtureFailure("case","REQUEST_TIMEOUT"));},10000);
    request.end(payload);
  });
}
async function directoryIdentity(path){
  const info=await lstat(path,{bigint:true});
  if(!info.isDirectory()||info.isSymbolicLink())throw new FixtureFailure("lifecycle","OWNERSHIP_MISMATCH");
  return {dev:info.dev,ino:info.ino,real:await realpath(path)};
}
async function unchangedDirectory(path,identity){
  if(!identity)return false;
  try{const current=await directoryIdentity(path);return current.dev===identity.dev&&current.ino===identity.ino&&current.real===identity.real;}
  catch{return false;}
}
async function execute(options,input,definition){
  const result={ok:false,version:VERSION,scope:"owned-local-disposable-postgres",wire:options.wire,
    deploymentChecked:false,providerChecked:false,cases:[],cleanupConfirmed:false};
  let work,pg,workIdentity,pgIdentity,started=false,attempted=false,child;
  const onSignal=()=>{cancelled=true;};
  process.on("SIGINT",onSignal);process.on("SIGTERM",onSignal);
  try{
    work=await mkdtemp(join(tmpdir(),"aip-dev-fixture-"));
    // mkdtemp creates a new private directory; never open a supplied data dir.
    workIdentity=await directoryIdentity(work);
    pg=join(work,"pg");
    // Retain the actual original authoring form and file suffix rather than
    // turning embedded definitions into a different grammar.
    const form=options.definition.endsWith(".aip")?".aip":options.definition.endsWith(".e.py")?".e.py":options.definition.endsWith(".e.ts")?".e.ts":null;
    if(!form)fail("definition","BAD_DEFINITION_FORM");
    const source=join(work,"app"+form);
    await writeFile(source,definition,{flag:"wx",mode:0o600});
    json(options.aip,["service","check",source,"--for-postgres-init"],"check");
    const catalog=json(options.aip,["service","catalog",source,"--wire",options.wire,"--canonical"],"catalog");
    const fingerprint=catalog.legacyFingerprints?.["all-extensions"];
    if(!/^[a-f0-9]{64}$/u.test(fingerprint??""))fail("catalog","BAD_FINGERPRINT");
    const password=randomBytes(32).toString("hex"), pwfile=join(work,"password");
    await writeFile(pwfile,password+"\n",{flag:"wx",mode:0o600});
    const port=await freePort();
    const pgTool=name=>join(options.pgBin,name);
    run(pgTool("initdb"),["-D",pg,"--username=aip_fixture","--pwfile="+pwfile,
      "--auth-local=scram-sha-256","--auth-host=scram-sha-256","--encoding=UTF8","--no-locale"],"postgres-init",{},{timeout:60000});
    pgIdentity=await directoryIdentity(pg);
    attempted=true;
    run(pgTool("pg_ctl"),["-D",pg,"-l",join(work,"postgres.log"),"-w","-t","20","-o",
      "-h 127.0.0.1 -p "+port+" -c unix_socket_directories='' -c listen_addresses=127.0.0.1","start"],"postgres-start",{},{timeout:30000});
    started=true;
    const psql=sql=>run(pgTool("psql"),["-X","-qAt","-v","ON_ERROR_STOP=1","-h","127.0.0.1","-p",String(port),"-U","aip_fixture","-d","postgres","-c",sql],"postgres-query",{PGPASSWORD:password});
    const dataDirectory=psql("SHOW data_directory").trim();
    if(await realpath(dataDirectory)!==await realpath(pg))fail("postgres","OWNERSHIP_MISMATCH");
    const dbEnv={AIP_FIXTURE_DATABASE:"postgresql://aip_fixture:"+password+"@127.0.0.1:"+port+"/postgres"};
    const idp=join(work,"idp"), tokens=new Map();
    for(const principal of input.principals){
      const token=run(process.execPath,[join(root,"dev-jwt.mjs"),"--dir",idp,"--subject",principal.subject],"dev-jwt").trim();
      if(!/^[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+$/u.test(token))fail("dev-jwt","BAD_TOKEN");
      tokens.set(principal.subject,token);
    }
    const schema="aip_fixture_"+randomUUID().replaceAll("-","");
    const config=join(work,"service.json");
    await writeFile(config,JSON.stringify({schema,database_url_env:"AIP_FIXTURE_DATABASE",listen:"127.0.0.1:0",wire:options.wire,
      auth:{issuer:"https://issuer.example",audience:"aip-api",jwks:{kind:"file",path:join(idp,"jwks.json")}}}),{flag:"wx",mode:0o600});
    const init=json(options.aip,["service","init",source,"--config",config],"init",dbEnv);
    if(init.schema!==schema)fail("init","SCHEMA_OWNERSHIP");
    // Fixture data is explicit and local. No default provider/worker is enabled.
    for(const seed of input.seed)psql(seedSql(schema,seed));
    for(const principal of input.principals){
      const bound=json(options.aip,["service","principal","--config",config,"bind","--subject",principal.subject,"--actor",principal.actor],"principal",dbEnv);
      if(bound.affected!==1)fail("principal","NOT_BOUND");
    }
    child=spawn(options.aip,["service","serve",source,"--config",config],{env:{...env,...dbEnv},cwd:work,stdio:["ignore","pipe","pipe"]});
    const ready=await waitForServiceStart(child,{accept:line=>validListenAddress(line.address)&&
      line.fingerprint===fingerprint&&line.idWire===(options.wire==="decimal"?"decimal-string-v13":"safe-number-v13")&&line.authentication==="jwt-access-token"});
    if(!ready.started)fail("serve","NOT_READY");
    for(const entry of input.cases){
      checkpoint();
      if(child.pid===undefined||child.exitCode!==null||child.signalCode!==null)fail("serve","SERVICE_EXITED");
      const report={name:entry.name,passed:false};
      result.cases.push(report);
      let response;
      try{
        response=await localRequest(Number(ready.address.split(":")[1]),entry.route,tokens.get(entry.subject),fingerprint,entry.body);
        if(child.exitCode!==null||child.signalCode!==null)fail("serve","SERVICE_EXITED");
        report.status=response.status;
        report.passed=response.status===entry.expect.status&&expected(response.body,entry.expect.body);
      }catch(e){if(e instanceof FixtureFailure)throw e;fail("case","REQUEST_FAILED");}
      if(!report.passed)fail("case","EXPECTATION_FAILED");
    }
    result.ok=true;
  }catch(e){
    result.failure=e instanceof FixtureFailure?{stage:e.stage,code:e.code}:{stage:"fixture",code:"LOCAL_IO"};
  }finally{
    let clean=true;
    if(child)try{await stopServiceProcess(child);}catch{clean=false;}
    const sameWork=work?await unchangedDirectory(work,workIdentity):true;
    if(!sameWork)clean=false;
    const samePg=attempted&&sameWork?await unchangedDirectory(pg,pgIdentity):false;
    if(attempted&&!samePg)clean=false;
    if(attempted&&samePg){
      // Only control the exact cluster this invocation initialized. Never
      // remove its data if process shutdown cannot be confirmed.
      const pgctl=join(options.pgBin,"pg_ctl");
      const status=()=>spawnSync(pgctl,["-D",pg,"status"],{env,encoding:"utf8",timeout:10000,maxBuffer:MAX_BYTES});
      const before=status();
      if(before.error||before.signal||![0,3].includes(before.status))clean=false;
      else if(before.status===0){
        const stop=spawnSync(pgctl,["-D",pg,"-m","fast","-w","-t","20","stop"],{env,encoding:"utf8",timeout:30000,maxBuffer:MAX_BYTES});
        const after=status();
        if(stop.error||stop.signal||stop.status!==0||after.error||after.signal||after.status!==3)clean=false;
      }else if(!started){
        // A timed-out/failed start was never positively observed. Retain the
        // owned data rather than deleting while startup may still be in flight.
        clean=false;
      }
    }
    if(work&&clean)try{
      if(!await unchangedDirectory(work,workIdentity))clean=false;
      else await rm(work,{recursive:true,force:true});
    }catch{clean=false;}
    result.cleanupConfirmed=clean;
    if(!clean){result.ok=false;result.failure={stage:"cleanup",code:"OWNED_CLEANUP_UNCONFIRMED"};}
    process.removeListener("SIGINT",onSignal);process.removeListener("SIGTERM",onSignal);
  }
  return result;
}
async function main(){
  const parsed=verificationArgs(process.argv.slice(2),{"--aip":null,"--pg-bin":null,"--definition":null,"--fixture":null,"--wire":["decimal","safe"]});
  if(parsed.help){console.log(usage);return;}
  const v=parsed.values;
  if(!["--aip","--pg-bin","--definition","--fixture","--wire"].every(k=>Object.hasOwn(v,k)))fail("arguments","BAD_ARGS");
  const opts={aip:resolve(v["--aip"]),pgBin:resolve(v["--pg-bin"]),definition:resolve(v["--definition"]),wire:v["--wire"]};
  let input;
  try{input=validate(fixtureJson(await bytes(resolve(v["--fixture"]),"fixture")));}
  catch(e){if(e instanceof FixtureFailure)throw e;fail("fixture","BAD_JSON");}
  const definition=await bytes(opts.definition,"definition");
  const report=await execute(opts,input,definition);
  console.log(JSON.stringify(report));process.exitCode=report.ok?0:1;
}
main().catch(e=>{
  console.log(JSON.stringify({ok:false,version:VERSION,cases:[],cleanupConfirmed:true,failure:e instanceof FixtureFailure?{stage:e.stage,code:e.code}:{stage:"arguments",code:"BAD_ARGS"}}));
  process.exitCode=1;
});
