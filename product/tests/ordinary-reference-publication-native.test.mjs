// DATA-05: explicit raw reference publication is different from target
// visibility and independently authorized literal reference writes.
import assert from "node:assert/strict";
import {readFileSync} from "node:fs";
import {join} from "node:path";
import {after,test} from "node:test";
import {cleanupTemp,root,startFixture} from "../test-support/service-fixture.mjs";
import {pythonRun,sdkEntry,tsClient} from "./final-support.mjs";
const definition=readFileSync(join(root,"product/tests/fixtures/ordinary-reference-publication/app.aip"),"utf8");
const A="00000000-0000-4000-8000-000000000001",B="00000000-0000-4000-8000-000000000002",C="00000000-0000-4000-8000-000000000003",missing="00000000-0000-4000-8000-000000000099";
const seed=`INSERT INTO \${S}.curator(id) VALUES(1),(2);
INSERT INTO \${S}.album(id,owner_id,label,visible) VALUES ('${A}',1,'North',true),('${B}',2,'Other',true),('${C}',1,'Frost',true);
INSERT INTO \${S}.artifact(id,owner_id,private_album_id,public_album_id,quantity) VALUES
(1,1,'${A}','${A}',10),(2,1,'${B}','${B}',20),(3,1,'${C}','${C}',30),(4,2,'${B}','${B}',99),(5,1,'${B}','${B}',5);
SELECT setval(pg_get_serial_sequence('\${S}.artifact','id'),10,true);`;
after(cleanupTemp);
test("window cannot partition a nonpublished reference",{timeout:30000},async()=>{
    const refused=await startFixture({definition:definition.replace("refIds publicAlbum",""),serve:false,allowCheckFailure:true});
    try{assert.equal(refused.checked,false);assert.match(refused.check.stdout+refused.check.stderr,/refIds/u);}
    finally{await refused.stop();}
});
for(const wire of ["decimal","safe"])test("ordinary mixed UUID/Id reference publication ("+wire+")",{timeout:120000},async()=>{
    const f=await startFixture({definition,seed,wire,actors:{alice:1,bob:2},sdkImport:sdkEntry});
    try{
      const id=n=>wire==="safe"?n:String(n);
      const q={read:"Artifact",select:["id","privateAlbum","publicAlbum","quantity"],sort:[{field:"id"}]};
      const nested={read:"Artifact",select:["id",{privateAlbum:{select:["id","label"]}},{publicAlbum:{select:["id","label"]}}],sort:[{field:"id"}]};
      const win={read:"Artifact",window:["seq","running"],select:["id","publicAlbum","quantity"]};
      const raw=async(query,token="alice")=>{const r=(await f.post("/read",{query},{token})).body;assert.equal(r.ok,true,JSON.stringify(r));return r.rows;};
      const oracle=(token)=>JSON.parse(f.sql("SELECT COALESCE(json_agg(json_build_object('id',a.id::text,'privateAlbum',CASE WHEN p.owner_id="+(token==="alice"?1:2)+" AND p.visible THEN p.id ELSE NULL END,'publicAlbum',a.public_album_id,'quantity',a.quantity) ORDER BY a.id),'[]') FROM ${S}.artifact a JOIN ${S}.album p ON p.id=a.private_album_id WHERE a.owner_id="+(token==="alice"?1:2))).map(r=>({...r,id:id(Number(r.id))}));
      async function generatedRead(query,token="alice"){
        const ts=(await (await tsClient(f,token)).read(query)).rows;
        const py=pythonRun(f,`
print(json.dumps(binding.read_artifact(client,json.loads(os.environ["QUERY"]))))
`,{token,env:{QUERY:JSON.stringify(query)}});
        const expected=await raw(query,token);
        assert.deepEqual(ts,expected);assert.deepEqual(py,expected);
        return expected;
      }
      const windowOracle=()=>JSON.parse(f.sql("SELECT COALESCE(json_agg(json_build_object('id',id::text,'publicAlbum',public_album_id,'quantity',quantity,'seq',seq,'running',running::text) ORDER BY public_album_id,quantity,id),'[]') FROM (SELECT id,public_album_id,quantity,row_number() OVER(PARTITION BY public_album_id ORDER BY quantity,id) AS seq,sum(quantity) OVER(PARTITION BY public_album_id ORDER BY quantity,id ROWS UNBOUNDED PRECEDING) AS running FROM ${S}.artifact WHERE owner_id=1) exact")).map(r=>({...r,id:id(Number(r.id))}));
      async function generatedWindow(partition){
        const opts={window:win.window,select:win.select,...(partition?{partition}:{})};
        const ts=(await (await tsClient(f,"alice")).window("Artifact",opts)).rows;
        const py=pythonRun(f,`
print(json.dumps(binding.window_artifact(client,**json.loads(os.environ["OPTIONS"]))))
`,{token:"alice",env:{OPTIONS:JSON.stringify(opts)}});
        const expected=await raw({...win,...(partition?{partition}:{})});
        assert.deepEqual(ts,expected);assert.deepEqual(py,expected);
        return expected;
      }
      assert.deepEqual(await generatedRead(q),oracle("alice"));
      assert.deepEqual(await generatedRead(q,"bob"),oracle("bob"));
      const children=await generatedRead(nested);
      assert.deepEqual(children,[{id:id(1),privateAlbum:{id:A,label:"North"},publicAlbum:{id:A,label:"North"}},{id:id(2),privateAlbum:null,publicAlbum:null},{id:id(3),privateAlbum:{id:C,label:"Frost"},publicAlbum:{id:C,label:"Frost"}},{id:id(5),privateAlbum:null,publicAlbum:null}]);
      assert.deepEqual(await generatedWindow(),windowOracle());
      assert.deepEqual(await generatedWindow({publicAlbum:B}),windowOracle().filter(r=>r.publicAlbum===B));
      // Explicit publication of a raw target UUID does not permit a write referencing
      // a target the caller cannot see; nonexistent and hidden stay indistinguishable.
      const snapshot=()=>f.sql("SELECT json_agg(row_to_json(a) ORDER BY id)::text FROM ${S}.artifact a");
      const before=snapshot();
      const writer=await tsClient(f,"alice");
      async function create(privateAlbum,publicAlbum,key){
        return writer.bundle({atomic:[{create:"Artifact",values:{owner:id(1),privateAlbum,publicAlbum,quantity:8}}]},{key});
      }
      for(const [privateAlbum,publicAlbum,key] of [[B,A,"hidden-private"],[A,B,"hidden-published"],[missing,A,"missing-private"],[A,missing,"missing-published"]]){
        const r=await create(privateAlbum,publicAlbum,key);
        assert.equal(r.ok,false,JSON.stringify(r));assert.equal(r.code,"WIRE.MISSING_TARGET");
      }
      const pyWrites=pythonRun(f,`
def make(private,public,key):
    return binding.create_artifact(client,{"owner":int(os.environ["OWNER"]) if binding.ID_WIRE=="safe-number-v13" else os.environ["OWNER"],"privateAlbum":private,"publicAlbum":public,"quantity":7},key=key)
print(json.dumps([make(os.environ["A"],os.environ["B"],"py-hidden"),make(os.environ["A"],os.environ["MISSING"],"py-missing")]))
`,{token:"alice",env:{A,B,MISSING:missing,OWNER:"1"}});
      assert.ok(pyWrites.every(r=>!r.ok&&r.code==="WIRE.MISSING_TARGET"),JSON.stringify(pyWrites));
      assert.equal(snapshot(),before);
      const good=await create(A,A,"visible-create");assert.equal(good.ok,true,JSON.stringify(good));
      assert.equal((await generatedRead(q)).length,5);
      const hide=await writer.apply({apply:"Album.hide",target:{ids:[C]}},{key:"hide"});
      assert.equal(hide.ok,true,JSON.stringify(hide));
      const after=await generatedRead(q);
      assert.deepEqual(after,oracle("alice"));
      const hidden=after.find(r=>r.id===id(3));assert.equal(hidden.privateAlbum,null);assert.equal(hidden.publicAlbum,C);
      const afterChildren=(await generatedRead(nested)).find(r=>r.id===id(3));assert.equal(afterChildren.privateAlbum,null);assert.equal(afterChildren.publicAlbum,null);
      assert.deepEqual(await generatedWindow({publicAlbum:C}),windowOracle().filter(r=>r.publicAlbum===C));
      const denied=await create(A,C,"after-hide");assert.equal(denied.ok,false,JSON.stringify(denied));assert.equal(denied.code,"WIRE.MISSING_TARGET");
    }finally{await f.stop();}
});
