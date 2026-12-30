// Actual generated SDK field search, independent SQL and counted HTTP reads.
import assert from "node:assert/strict";
import {spawn} from "node:child_process";
import {once} from "node:events";
import {readFileSync} from "node:fs";
import {createServer} from "node:http";
import {join} from "node:path";
import {createInterface} from "node:readline";
import {after,test} from "node:test";
import {connect} from "../sdk/index.ts";
import {cleanupTemp,root,startFixture} from "../test-support/service-fixture.mjs";
const dir=join(root,"product/tests/fixtures/ordinary-reference-registry");
const definition=readFileSync(join(dir,"app.aip"),"utf8");
const seed=[
  "INSERT INTO ${S}.contributor(id,handle,contact,editor) VALUES(1,'keeper-aster','aster@private.invalid',false),(2,'lead-mira','mira@private.invalid',true),(3,'keeper-nova','nova@private.invalid',false),(4,'guest-echo','echo@private.invalid',false),(5,'staff-sol','sol@private.invalid',false),(6,'assistant-vale','vale@private.invalid',false)",
  "INSERT INTO ${S}.collection(id,label,description) VALUES(11,'Acoustic Lab','Resonance calibration items'),(22,'Optical Lab','Light transmission')",
  "INSERT INTO ${S}.reference_sample(id,collection_id,author_id,author_handle,title,catalogued) VALUES(101,11,1,'keeper-aster','keeper-aster reference tone',true),(102,22,3,'keeper-nova','Pulse reference',true),(103,11,1,'keeper-aster','keeper-aster concealed reference',false)",
  "INSERT INTO ${S}.annotation(id,sample_id,author_id,author_handle,editor_handle,content,revision) VALUES(201,101,1,'keeper-aster',NULL,'Resonant sweep',0),(202,102,3,'keeper-nova',NULL,'Pulse notes',0),(203,103,1,'keeper-aster',NULL,'concealed material',0)",
].join(";")+";";
after(cleanupTemp);
async function proxy(f){
  const queries=[];
  const server=createServer(async(req,res)=>{
    try{
      if(!["/read","/session","/contract"].includes(req.url)){res.writeHead(404);res.end();return;}
      const parts=[];for await(const part of req)parts.push(part);
      const body=Buffer.concat(parts);
      if(req.url==="/read")queries.push(JSON.parse(body.toString("utf8")).query);
      const headers=new Headers();
      for(const [name,value] of Object.entries(req.headers)){
        if(value===undefined||["host","connection","content-length","transfer-encoding","accept-encoding"].includes(name.toLowerCase()))continue;
        headers.set(name,Array.isArray(value)?value.join(","):value);
      }
      const r=await fetch(f.base+req.url,{method:req.method,headers,...(req.method==="POST"?{body}: {})});
      const out=Buffer.from(await r.arrayBuffer());
      res.writeHead(r.status,{"content-type":r.headers.get("content-type")||"application/json","content-length":out.length,...(r.headers.get("x-aip-request-id")?{"x-aip-request-id":r.headers.get("x-aip-request-id")}: {})});
      res.end(out);
    }catch{res.writeHead(500);res.end();}
  });
  server.listen(0,"127.0.0.1");await once(server,"listening");
  return {base:"http://127.0.0.1:"+server.address().port,queries,
    stop:()=>new Promise(resolve=>{server.close(resolve);server.closeAllConnections?.();})};
}
async function view(f,base){
  const child=spawn("python3",["-B",join(dir,"view.py")],{cwd:f.dir,env:{...process.env,PYTHONDONTWRITEBYTECODE:"1",PYTHONPATH:[f.dir,join(root,"product/python")].join(":"),AIP_TEST_BASE:base,AIP_TEST_VIEW_TOKEN:f.tokens.reader,AIP_TEST_DISPLAY_NAME:"keeper-nova"},stdio:["ignore","pipe","pipe"]});
  const lines=createInterface({input:child.stdout});
  let stderr="",timer;
  child.stderr.setEncoding("utf8");child.stderr.on("data",chunk=>{stderr+=chunk;});
  const stop=async()=>{lines.close();if(child.exitCode===null&&child.signalCode===null){const done=once(child,"exit");child.kill("SIGTERM");await done;}};
  try{
    const data=await Promise.race([once(lines,"line").then(([line])=>JSON.parse(line)),once(child,"exit").then(([code])=>{throw new Error("view exit "+code+": "+stderr);}),new Promise((_,reject)=>{timer=setTimeout(()=>reject(new Error("view timeout "+stderr)),10000);})]);
    return {base:"http://127.0.0.1:"+data.port,stop};
  }catch(error){await stop();throw error;}finally{clearTimeout(timer);}
}
const hitRows=html=>[...html.matchAll(/<li data-kind="([a-z_]+)" data-id="([0-9]+)">([^<]*)<\/li>/g)].map(m=>[m[1],Number(m[2]),m[3]]);
const directoryRows=html=>{
  const body=/<tbody>([\s\S]*?)<\/tbody>/.exec(html);assert.ok(body);
  return [...body[1].matchAll(/<tr data-id="([0-9]+)"><td><strong>([^<]*)<\/strong><\/td><\/tr>/g)].map(m=>[Number(m[1]),m[2]]);
};
for(const wire of ["decimal","safe"]){
  test(`independent reference registry field search and scoped directory (${wire})`,{timeout:120_000},async()=>{
    const f=await startFixture({definition,seed,wire,actors:{reader:3,editor:2},sdkImport:join(root,"product/sdk/index.ts")});
    let relay,host;
    try{
      const id=n=>wire==="safe"?n:String(n);
      const {contract}=await import(join(f.dir,"binding.ts"));
      const sdk=who=>connect(f.base,f.tokens[who],contract);
      const edit=await sdk("editor").bundle({atomic:[{apply:"Annotation.revise",target:{ids:[id(201)]},values:{content:"Resonant sweep corrected"},expect:{revision:0}}]},{key:"reference-edit"});
      assert.equal(edit.ok,true,JSON.stringify(edit));
      assert.equal(f.sql("SELECT editor_handle FROM ${S}.annotation WHERE id=201"),"lead-mira");
      assert.equal(f.sql("SELECT revision FROM ${S}.annotation WHERE id=201"),"1");
      const field=async(resource,field,value)=>(await sdk("reader").read({read:resource,select:["id"],filter:[{field,op:"contains",value}]})).rows.map(row=>row.id);
      assert.deepEqual(await field("ReferenceSample","author_handle","aster"),[id(101)]);
      assert.deepEqual(await field("ReferenceSample","title","reference tone"),[id(101)]);
      assert.deepEqual(await field("Annotation","author_handle","nova"),[id(202)]);
      assert.deepEqual(await field("Annotation","editor_handle","mira"),[id(201)]);
      assert.deepEqual(await field("Collection","description","Resonance"),[id(11)]);
      assert.deepEqual(await field("Collection","label","Acoustic"),[id(11)]);
      assert.deepEqual(await field("Annotation","content","corrected"),[id(201)]);
      assert.deepEqual(await field("Contributor","handle","aster"),[id(1)]);
      const privateFilter=await f.post("/read",{query:{read:"Contributor",select:["id"],filter:[{field:"contact",op:"contains",value:"aster@"}] }},{token:"reader"});
      assert.equal(privateFilter.body.ok,false);assert.equal(privateFilter.body.code,"WIRE.FILTER_NOT_ALLOWED");
      const privateSelect=await f.post("/read",{query:{read:"Contributor",select:["id","contact"]}},{token:"reader"});
      assert.equal(privateSelect.body.ok,false);
      await assert.rejects(()=>field("Contributor","contact","aster@"),/WIRE\.FILTER_NOT_ALLOWED/);
      relay=await proxy(f);host=await view(f,relay.base);
      const sqlRows={
        collection:()=>JSON.parse(f.sql("SELECT json_agg(json_build_array(id,label,description) ORDER BY id) FROM ${S}.collection")),
        sample:()=>JSON.parse(f.sql("SELECT json_agg(json_build_array(id,title,author_handle) ORDER BY id) FROM ${S}.reference_sample WHERE catalogued")),
        annotation:()=>JSON.parse(f.sql("SELECT json_agg(json_build_array(n.id,n.content,n.author_handle,n.editor_handle) ORDER BY n.id) FROM ${S}.annotation n JOIN ${S}.reference_sample s ON n.sample_id=s.id WHERE s.catalogued")),
        contributor:()=>JSON.parse(f.sql("SELECT json_agg(json_build_array(id,handle) ORDER BY id) FROM ${S}.contributor")),
      };
      const allKinds=["collection","sample","annotation","contributor"];
      const oracle=(term,kind)=>(kind==="all"?allKinds:[kind]).flatMap(k=>sqlRows[k]().filter(row=>row.slice(1).some(v=>typeof v==="string"&&v.includes(term))).map(([id,label])=>[k,id,label]));
      const page=async(path,qs)=>{
        const before=relay.queries.length;
        const response=await fetch(host.base+path+"?"+new URLSearchParams(qs));
        assert.equal(response.status,200);
        assert.match(response.headers.get("content-type"),/text\/html/);
        const html=await response.text();
        assert.ok(html.startsWith("<main><nav>keeper-nova</nav>"));
        assert.doesNotMatch(html,/@private\.invalid/);
        return {html,reads:relay.queries.slice(before)};
      };
      const checked=async(q,kind,reads)=>{
        const r=await page("/find",{q,kind});
        const rows=hitRows(r.html);
        assert.deepEqual(rows,oracle(q,kind));
        assert.equal(r.reads.length,reads,JSON.stringify(r.reads));
        assert.ok(r.html.includes('id="results"'));
        assert.ok(r.html.includes("<h2>"+q+"</h2>"));
        assert.equal(new Set(rows.map(row=>row[0]+":"+row[1])).size,rows.length);
        return rows;
      };
      assert.deepEqual(await checked("keeper-aster","all",8),[["sample",101,"keeper-aster reference tone"],["annotation",201,"Resonant sweep corrected"],["contributor",1,"keeper-aster"]]);
      assert.deepEqual(await checked("lead-mira","annotation",3),[["annotation",201,"Resonant sweep corrected"]]);
      assert.deepEqual(await checked("Resonance","collection",2),[["collection",11,"Acoustic Lab"]]);
      assert.deepEqual(await checked("keeper-aster","sample",2),[["sample",101,"keeper-aster reference tone"]]);
      assert.deepEqual(await checked("ast","sample",2),[["sample",101,"keeper-aster reference tone"]]);
      assert.deepEqual(await checked("x".repeat(50),"sample",2),[]);
      for(const [q,error] of [["ab","bounds"],["x".repeat(51),"bounds"],["   ","required"]]){
        const result=await page("/find",{q,kind:"all"});
        assert.equal(result.reads.length,0);assert.ok(result.html.includes('data-error="'+error+'"'));assert.ok(!result.html.includes('id="results"'));
      }
      const kindError=await page("/find",{q:"aster",kind:"bogus"});assert.equal(kindError.reads.length,0);assert.ok(kindError.html.includes('data-error="type"'));assert.ok(!kindError.html.includes('id="results"'));
      const absentType=await page("/find",{q:"aster"});assert.equal(absentType.reads.length,0);assert.ok(absentType.html.includes('data-error="type"'));
      const absentQuery=await page("/find",{kind:"all"});assert.equal(absentQuery.reads.length,0);assert.ok(absentQuery.html.includes('data-error="required"'));
      const all=await page("/directory",{});
      const expectedAll=sqlRows.contributor();assert.deepEqual(directoryRows(all.html),expectedAll);
      assert.equal(all.reads.length,1);assert.equal(all.reads[0].filter,undefined);
      assert.ok(!all.html.includes('data-error')&&!all.html.includes('id="matching"'));
      const cases=[["ast",[[1,"keeper-aster"]]],["x".repeat(50),[]],["aster",[[1,"keeper-aster"]]],["keeper-",[[1,"keeper-aster"],[3,"keeper-nova"]]],["ASTER",[]],["aster@private.invalid",[]]];
      for(const [q,expected] of cases){
        // The query itself may equal a synthetic private address, so the
        // response heading can echo the requested text; stored addresses must
        // be absent from the result table, not from a correctly escaped heading.
        const before=relay.queries.length;
        const response=await fetch(host.base+"/directory?"+new URLSearchParams({q}));assert.equal(response.status,200);
        const html=await response.text();assert.ok(html.includes("<nav>keeper-nova</nav>"));
        const rows=directoryRows(html);
        assert.deepEqual(rows,expected);assert.deepEqual(rows,expectedAll.filter(([_,name])=>name.includes(q)));
        assert.ok(html.includes('<h2 id="matching">'+q+'</h2>'));
        assert.doesNotMatch(/<tbody>([\s\S]*?)<\/tbody>/.exec(html)[1],/@private\.invalid/);
        const reads=relay.queries.slice(before);assert.equal(reads.length,1);
        assert.deepEqual(reads[0].filter,[{field:"handle",op:"contains",value:q}]);
      }
      for(const [q,error] of [["ab","bounds"],["x".repeat(51),"bounds"],["   ","required"]]){
        const invalid=await page("/directory",{q});
        assert.ok(invalid.html.includes('data-error="'+error+'"'));assert.ok(!invalid.html.includes('id="matching"'));
        assert.deepEqual(directoryRows(invalid.html),expectedAll);
        assert.equal(invalid.reads.length,1);assert.equal(invalid.reads[0].filter,undefined);
      }
    }finally{
      try{if(host)await host.stop();}finally{try{if(relay)await relay.stop();}finally{await f.stop();}}
    }
  });
}
