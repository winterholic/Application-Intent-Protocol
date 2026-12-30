// DATA-02: existing external data is not rewritten by adoption. Generated typed
// readers must reject any actual row outside the declared field range.
import assert from "node:assert/strict";
import {spawn,spawnSync} from "node:child_process";
import {createHash,randomUUID} from "node:crypto";
import {once} from "node:events";
import {createInterface} from "node:readline";
import {readFileSync,writeFileSync,mkdirSync,mkdtempSync,rmSync} from "node:fs";
import {tmpdir} from "node:os";
import {join,resolve} from "node:path";
import {test} from "node:test";
import {requireTestDatabase} from "../test-support/postgres-guard.mjs";
import {pythonRun,sdkEntry,tsClient} from "./final-support.mjs";
const root=resolve(import.meta.dirname,"../..");
const bin=resolve(process.env.AIP_BIN??join(root,"target/debug/aip"));
const dsn=requireTestDatabase().raw;
const definition=join(root,"product/tests/fixtures/ordinary-adopted-read-ranges/app.aip");
for(const wire of ["decimal","safe"])test("ordinary adopted read ranges ("+wire+")",{timeout:120000},async()=>{
    const dir=mkdtempSync(join(tmpdir(),"aip-adopt-ranges-"));
    const suffix=randomUUID().replaceAll("-","").slice(0,24),source="aip_src_"+suffix,schema="aip_sem_"+suffix;
    const infrastructure="aip_infra_"+createHash("sha256").update(schema).digest("hex").slice(0,52);
    const cfg=join(dir,"service.json"),mapping=join(dir,"mapping.json");
    const env={...process.env,AIP_ADOPT_RANGE_DB:dsn};
    const run=(program,args)=>{const r=spawnSync(program,args,{cwd:dir,env,encoding:"utf8",timeout:60000});assert.equal(r.status,0,program+"\n"+r.stdout+"\n"+r.stderr);return r.stdout.trim()};
    const sql=statement=>run("psql",["-X","-Atq","-v","ON_ERROR_STOP=1","-d",dsn,"-c",statement]);
    const cli=(...args)=>JSON.parse(run(bin,["service",...args]));
    const snapshot=()=>JSON.parse(sql("SELECT json_agg(row_to_json(m) ORDER BY id) FROM "+source+".measurement m"));
    let sourceOwned=false,targetOwned=false,infraOwned=false,server,lines;
    try{
        assert.equal(sql("SELECT count(*) FROM pg_namespace WHERE nspname IN ('"+source+"','"+schema+"','"+infrastructure+"')"),"0");
        sql("CREATE SCHEMA "+source);
        sourceOwned=true;
        sql("CREATE TABLE "+source+".registrar(id bigint PRIMARY KEY); CREATE TABLE "+source+".measurement(id bigint PRIMARY KEY,quantity integer NOT NULL,label text NOT NULL,note text NULL,visible boolean NOT NULL); INSERT INTO "+source+".registrar VALUES(1); INSERT INTO "+source+".measurement VALUES(1,0,'a😀é中',NULL,true),(2,10,'four','ok',true),(3,11,'good',NULL,true),(4,5,'abcde',NULL,true),(5,5,'ok','oversize',true),(6,4,'',NULL,true),(7,99,'hidden','hidden',false)");
        const before=snapshot();
        const idp=join(dir,"idp");mkdirSync(idp);
        const token=run(process.execPath,[join(root,"product/tools/dev-jwt.mjs"),"--dir",idp,"--subject","registrar"]);
        const settings={schema,database_url_env:"AIP_ADOPT_RANGE_DB",listen:"127.0.0.1:0",wire,auth:{issuer:"https://issuer.example",audience:"aip-api",jwks:{kind:"file",path:join(idp,"jwks.json")}}};
        writeFileSync(cfg,JSON.stringify(settings));
        assert.equal(cli("introspect","--config",cfg,"--source-schema",source,"--out",join(dir,"introspected.aip"),"--mapping-out",mapping).ok,true);
        writeFileSync(cfg,JSON.stringify({...settings,external_mapping:mapping}));
        const plan=cli("adopt-external",definition,"--config",cfg);
        assert.equal(plan.ok,true); assert.deepEqual(plan.businessDDL,[]);
        assert.equal(sql("SELECT count(*) FROM pg_namespace WHERE nspname IN ('"+schema+"','"+infrastructure+"')"),"0");
        assert.equal(cli("adopt-external",definition,"--config",cfg,"--apply",plan.digest).ok,true);
        targetOwned=true;
        const provision=cli("provision","--config",cfg);
        assert.equal(provision.ok,true); assert.equal(provision.infrastructureSchema,infrastructure);
        infraOwned=true;
        assert.equal(cli("principal","--config",cfg,"bind","--subject","registrar","--actor","1").ok,true);
        const fp=cli("gen",definition,"--wire",wire,"--out",join(dir,"binding.ts"),"--sdk-import",sdkEntry).fingerprint;
        assert.equal(cli("gen",definition,"--wire",wire,"--lang","python","--out",join(dir,"binding.py")).fingerprint,fp);
        server=spawn(bin,["service","serve",definition,"--config",cfg],{cwd:dir,env,stdio:["ignore","pipe","pipe"]});
        let stderr="";server.stderr.on("data",chunk=>stderr+=chunk);
        lines=createInterface({input:server.stdout});
        const event=await Promise.race([once(lines,"line").then(([line])=>JSON.parse(line)),once(server,"exit").then(()=>{throw Error(stderr)}),new Promise((_,reject)=>setTimeout(()=>reject(Error("startup "+stderr)),20000).unref())]);
        assert.equal(event.event,"listening");assert.equal(event.fingerprint,fp);
        const f={dir,base:"http://"+event.address,tokens:{registrar:token}};
        const id=n=>wire==="safe"?n:String(n);
        const queries=[1,2,3,4,5,6,7].map(n=>({read:"Measurement",select:["id","quantity","label","note"],filter:[{field:"id",op:"eq",value:id(n)}]}));
        async function raw(q){
          const res=await fetch(f.base+"/read",{method:"POST",headers:{"content-type":"application/json",authorization:"Bearer "+token,"x-aip-contract":fp},body:JSON.stringify({query:q})});
          const body=await res.json();assert.equal(body.ok,true,JSON.stringify(body));return body.rows;
        }
        const rawRows=[],ts=[];
        for(const q of queries){
          rawRows.push(await raw(q));
          try{ts.push({ok:true,rows:(await (await tsClient(f,"registrar")).read(q)).rows})}catch(e){ts.push({ok:false,code:e.code})}
        }
        const py=pythonRun(f,`
from aip_sdk import AipError
qs=json.loads(os.environ["QUERIES"])
raw=[client.read(q) for q in qs]
typed=[]
for q in qs:
    try: typed.append({"ok":True,"rows":binding.read_measurement(client,q)})
    except AipError as e: typed.append({"ok":False,"code":e.code})
try: win={"ok":True,"rows":binding.window_measurement(client,window=["position"],select=["id","quantity","label","note"])}
except AipError as e: win={"ok":False,"code":e.code}
raw_window=client.read({"read":"Measurement","window":["position"],"select":["id","quantity","label","note"]})
try: text_win={"ok":True,"rows":binding.window_measurement(client,window=["position"],select=["id","label","note"])}
except AipError as e: text_win={"ok":False,"code":e.code}
print(json.dumps({"raw":raw,"typed":typed,"window":win,"rawWindow":raw_window,"textWindow":text_win}))
`,{token:"registrar",env:{QUERIES:JSON.stringify(queries)}});
        assert.deepEqual(py.raw,rawRows);
        const oracle=before.filter(r=>r.visible).map(({visible,...r})=>({...r,id:id(r.id)}));
        assert.deepEqual(rawRows,[...oracle.map(r=>[r]),[]]);
        let tsWindow;
        try{tsWindow={ok:true,rows:(await (await tsClient(f,"registrar")).window("Measurement",{window:["position"],select:["id","quantity","label","note"]})).rows}}
        catch(e){tsWindow={ok:false,code:e.code}}
        assert.deepEqual(snapshot(),before,"adoption and reads never change source rows");
        console.log(JSON.stringify({wire,ts,py:py.typed,tsWindow,pyWindow:py.window,pyTextWindow:py.textWindow,rawWindow:py.rawWindow}));
        const expected=[{ok:true,rows:rawRows[0]},{ok:true,rows:rawRows[1]},...Array(4).fill({ok:false,code:"CLIENT.PROTOCOL_ERROR"}),{ok:true,rows:[]}];
        assert.deepEqual(ts,expected);
        assert.deepEqual(py.typed,expected);
        assert.deepEqual(tsWindow,{ok:false,code:"CLIENT.PROTOCOL_ERROR"});
        assert.deepEqual(py.window,{ok:false,code:"CLIENT.PROTOCOL_ERROR"});
        assert.deepEqual(py.textWindow,{ok:false,code:"CLIENT.PROTOCOL_ERROR"});
        const tsTextWindow=await (async()=>{try{return {ok:true,rows:(await (await tsClient(f,"registrar")).window("Measurement",{window:["position"],select:["id","label","note"]})).rows}}catch(e){return {ok:false,code:e.code}}})();
        assert.deepEqual(tsTextWindow,{ok:false,code:"CLIENT.PROTOCOL_ERROR"});
        // Dynamic client and source remain usable for a deliberate migration or audit;
        // a typed refusal does not mutate either the data or server policy.
        assert.deepEqual(await raw(queries[3]),rawRows[3]);
    }finally{
      if(server&&server.exitCode===null&&server.signalCode===null){const ended=once(server,"exit");server.kill("SIGTERM");await ended;}
      lines?.close();
      try{
        if(targetOwned)sql("DROP SCHEMA "+schema+" CASCADE");
        if(infraOwned)sql("DROP SCHEMA "+infrastructure+" CASCADE");
      }finally{
        try{if(sourceOwned)sql("DROP SCHEMA "+source+" CASCADE");}
        finally{rmSync(dir,{recursive:true,force:true});}
      }
    }
});
