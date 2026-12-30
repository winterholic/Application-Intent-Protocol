// R04: actual provider-selection and PDF custody through the documented local
// binary object interface, plus ordinary generated catalogue metadata.
import assert from "node:assert/strict";
import {createHash} from "node:crypto";
import {existsSync,lstatSync,mkdtempSync,readFileSync,readdirSync,rmSync} from "node:fs";
import {tmpdir} from "node:os";
import {join} from "node:path";
import {after,test} from "node:test";
import {cleanupTemp,root,startFixture} from "../test-support/service-fixture.mjs";
import {pythonRun,sdkEntry,tsClient} from "./final-support.mjs";

const definition=readFileSync(join(root,"product/tests/fixtures/ordinary-gallery-pdf/app.aip"),"utf8");
const seed="INSERT INTO ${S}.curator(id) VALUES(1),(2);";
// Tiny original PDF with a one-page plain-text gallery label, exact xref offsets.
function syntheticPdf(){
  const stream="BT /F1 16 Tf 40 100 Td (Gallery catalogue: synthetic receipt) Tj ET\n";
  const objects=[
    "<< /Type /Catalog /Pages 2 0 R >>",
    "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 360 180] /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>",
    "<< /Length "+Buffer.byteLength(stream)+" >>\nstream\n"+stream+"endstream",
    "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
  ];
  let text="%PDF-1.4\n";const offsets=[];
  for(let i=0;i<objects.length;i++){offsets.push(Buffer.byteLength(text));text+=(i+1)+" 0 obj\n"+objects[i]+"\nendobj\n";}
  const xref=Buffer.byteLength(text);
  text+="xref\n0 "+(objects.length+1)+"\n0000000000 65535 f \n";
  for(const offset of offsets)text+=String(offset).padStart(10,"0")+" 00000 n \n";
  text+="trailer\n<< /Size "+(objects.length+1)+" /Root 1 0 R >>\nstartxref\n"+xref+"\n%%EOF\n";
  const bytes=Buffer.from(text,"ascii");
  assert.equal(bytes.subarray(xref,xref+4).toString(),"xref");
  offsets.forEach((offset,index)=>assert.equal(bytes.subarray(offset,offset+7).toString(),(index+1)+" 0 obj"));
  return bytes;
}
const bytes=syntheticPdf();
const digest=createHash("sha256").update(bytes).digest("hex");
const query={read:"GalleryExhibit",select:["id","label","objectId"],sort:[{field:"id"}]};
after(cleanupTemp);
for(const wire of ["decimal","safe"])test("ordinary local provider original PDF ("+wire+")",{timeout:120000},async()=>{
  const directory=mkdtempSync(join(tmpdir(),"aip-gallery-pdf-"));
  let f;
  try{
    f=await startFixture({definition,seed,wire,sdkImport:sdkEntry,actors:{alice:1,bob:2},unboundSubjects:["unbound"],config:{objects:{kind:"local",directory,max_bytes:4096,max_total_bytes:4096,max_objects:1}}});
    const id=n=>wire==="safe"?n:String(n);
    const transfer=(method,path,{token="alice",contract=f.fingerprint,body}={})=>{
      const headers={};const bearer=f.tokens[token]??token;
      if(bearer)headers.authorization="Bearer "+bearer;
      if(contract)headers["x-aip-contract"]=contract;
      if(body!==undefined)headers["content-type"]="application/pdf";
      return fetch(f.base+path,{method,headers,body});
    };
    const checkError=async(response,status,code)=>{
      const error=await response.json();assert.equal(response.status,status,JSON.stringify(error));assert.equal(error.code,code,JSON.stringify(error));
    };
    const upload=async(token)=>{
      const response=await transfer("POST","/objects/put",{token,body:bytes});assert.equal(response.status,201);
      const metadata=await response.json();assert.equal(metadata.ok,true);
      assert.match(metadata.id,/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/u);
      assert.equal(metadata.size,bytes.length);assert.equal(metadata.contentType,"application/pdf");assert.equal(metadata.etag,digest);
      return metadata;
    };
    // Provider-side proof independently reads only this fixture's own generated
    // storage root. No application derives a public path from an object ID.
    const providerEntry=metadata=>{
      const namespaces=readdirSync(directory,{withFileTypes:true}).filter(e=>e.isDirectory()&&/^[0-9a-f]{64}$/u.test(e.name));
      const matches=namespaces.map(e=>join(directory,e.name,metadata.id)).filter(existsSync);
      assert.equal(matches.length,1,"one own provider object directory");
      assert.ok(lstatSync(matches[0]).isDirectory());
      const path=join(matches[0],"data"), meta=join(matches[0],"metadata.json");
      assert.ok(lstatSync(path).isFile());assert.ok(lstatSync(meta).isFile());
      assert.deepEqual(readFileSync(path),bytes);
      assert.deepEqual(JSON.parse(readFileSync(meta,"utf8")),{size:bytes.length,etag:digest,content_type:"application/pdf"});
      return matches[0];
    };
    const checkHeaders=response=>{
      assert.equal(response.headers.get("content-type"),"application/pdf");
      assert.equal(response.headers.get("etag"),'"'+digest+'"');
      assert.equal(response.headers.get("content-disposition"),"attachment");
      assert.equal(response.headers.get("cache-control"),"private, no-store");
      assert.equal(response.headers.get("x-content-type-options"),"nosniff");
    };
    const download=async(metadata,token="alice")=>{
      const response=await transfer("GET","/objects/"+metadata.id,{token});assert.equal(response.status,200);checkHeaders(response);
      assert.deepEqual(Buffer.from(await response.arrayBuffer()),bytes);
      const head=await transfer("HEAD","/objects/"+metadata.id,{token});assert.equal(head.status,200);checkHeaders(head);
      assert.equal(head.headers.get("content-length"),String(bytes.length));assert.equal((await head.arrayBuffer()).byteLength,0);
    };
    const aliceFile=await upload("alice"),bobFile=await upload("bob");
    const alicePath=providerEntry(aliceFile),bobPath=providerEntry(bobFile);
    assert.notEqual(alicePath.split("/").slice(-2,-1)[0],bobPath.split("/").slice(-2,-1)[0]);
    await download(aliceFile);await download(bobFile,"bob");
    await checkError(await transfer("GET","/objects/"+aliceFile.id,{token:"bob"}),404,"WIRE.NOT_FOUND");
    await checkError(await transfer("GET","/objects/"+aliceFile.id,{token:"unbound"}),200,"WIRE.UNAUTHENTICATED");
    await checkError(await transfer("GET","/objects/"+aliceFile.id,{contract:false}),200,"WIRE.CONTRACT_MISMATCH");
    await checkError(await transfer("POST","/objects/put",{body:Buffer.alloc(4097)}),413,"WIRE.PAYLOAD_TOO_LARGE");
    await checkError(await transfer("POST","/objects/put",{body:bytes}),413,"WIRE.PAYLOAD_TOO_LARGE");
    assert.equal(providerEntry(aliceFile),alicePath);assert.equal(providerEntry(bobFile),bobPath);
    const alice=await tsClient(f,"alice");
    const receipt=await alice.bundle(b=>{b.create("GalleryExhibit",{curator:id(1),label:"Synthetic gallery catalogue",objectId:aliceFile.id});},{key:"gallery-attachment"});
    assert.equal(receipt.ok,true,JSON.stringify(receipt));
    const expected=[{id:receipt.created[0].id,label:"Synthetic gallery catalogue",objectId:aliceFile.id}];
    assert.deepEqual((await alice.read(query)).rows,expected);
    assert.deepEqual((await (await tsClient(f,"bob")).read(query)).rows,[]);
    await f.restart();
    await download(aliceFile);await download(bobFile,"bob");
    assert.equal(providerEntry(aliceFile),alicePath);assert.equal(providerEntry(bobFile),bobPath);
    const py=pythonRun(f,`
import hashlib, urllib.request
query=json.loads(os.environ["QUERY"])
rows=binding.read_gallery_exhibit(client,query)
request=urllib.request.Request(os.environ["AIP_BASE"]+"/objects/"+rows[0]["objectId"],headers={"Authorization":"Bearer "+os.environ["AIP_TOKEN"],"x-aip-contract":binding.CONTRACT_FINGERPRINT})
with urllib.request.urlopen(request) as response:
    data=response.read()
    metadata={"size":len(data),"etag":response.headers["ETag"],"contentType":response.headers["Content-Type"],"sha256":hashlib.sha256(data).hexdigest()}
    assert data.startswith(b"%PDF-1.4")
print(json.dumps({"rows":rows,"metadata":metadata}))
`,{token:"alice",env:{QUERY:JSON.stringify(query)}});
    assert.deepEqual(py.rows,expected);
    assert.deepEqual(py.metadata,{size:bytes.length,etag:'"'+digest+'"',contentType:"application/pdf",sha256:digest});
    // Actual owner deletion is separately observed at provider and service; no
    // automatic application-record cascade is inferred from raw object API.
    const removed=await transfer("DELETE","/objects/"+aliceFile.id);assert.equal(removed.status,204);
    assert.equal(existsSync(alicePath),false);
    await checkError(await transfer("GET","/objects/"+aliceFile.id),404,"WIRE.NOT_FOUND");
    assert.equal(providerEntry(bobFile),bobPath);await download(bobFile,"bob");
    console.log(JSON.stringify({wire,sourcePdf:{size:bytes.length,sha256:digest},provider:"local filesystem exact bytes/metadata",service:py.metadata,catalogue:py.rows,ownerIsolation:true,restoredAfterRestart:true,deletedOwnerBytes:true}));
  }finally{try{if(f)await f.stop();}finally{rmSync(directory,{recursive:true,force:true});}}
});
