"""Synthetic L4 orchestration, native owner authorization + local provider, no real AI."""
import os,json,time,threading,http.client,hashlib,uuid
from http.server import ThreadingHTTPServer,BaseHTTPRequestHandler
from aip_sdk import connect
import binding
U="http://127.0.0.1:56493"; FP=binding.CONTRACT_FINGERPRINT
TOK={a:os.environ["TOKEN_"+a] for a in "AB"}
EMBED=os.environ["APP06_EMBED_KEY"];STREAM=os.environ["APP06_STREAM_KEY"]
t0=time.monotonic(); entered=threading.Event();release=threading.Event(); provider=[];objects=[]
def sha(b):return hashlib.sha256(b).hexdigest()
def log(event,**kw):
    out=json.dumps({"event":event,"ms":round((time.monotonic()-t0)*1000),**kw},sort_keys=True)
    assert EMBED not in out and STREAM not in out and all(x not in out for x in TOK.values())
    print(out,flush=True)
class Provider(BaseHTTPRequestHandler):
    def log_message(self,*_):pass
    def do_POST(self):
        n=int(self.headers.get("content-length","0"))
        if not 0<n<=2048: self.send_error(400);return
        body=json.loads(self.rfile.read(n))
        if self.path=="/embeddings" and self.headers.get("authorization")=="Bearer "+EMBED:
            inputs=body["input"];assert isinstance(inputs,list) and len(inputs)<=2
            provider.append(("embed",len(inputs)))
            data={"data":[{"index":i,"embedding":[1,0] if "alpha" in s else [0,1]} for i,s in enumerate(inputs)]}
            b=json.dumps(data).encode();self.send_response(200);self.send_header("Content-Type","application/json");self.send_header("Content-Length",str(len(b)));self.end_headers();self.wfile.write(b)
        elif self.path=="/stream" and self.headers.get("authorization")=="Bearer "+STREAM:
            mode=body["mode"];assert mode in ("positive","session-stale","source-stale")
            provider.append(("stream",mode))
            self.send_response(200);self.send_header("Content-Type","text/event-stream");self.end_headers()
            self.wfile.write(b'data: {"seq":1,"text":"fixture-"}\n\n');self.wfile.flush()
            if mode!="positive":
                entered.set()
                if not release.wait(5):return
            self.wfile.write(b'data: {"seq":2,"text":"result"}\n\ndata: {"done":true}\n\n');self.wfile.flush()
        else:self.send_error(403)
def raw(a,method,path,data=None,media=None):
    c=http.client.HTTPConnection("127.0.0.1",56493,timeout=6)
    headers={"authorization":"Bearer "+TOK[a],"x-aip-contract":FP}
    if data is not None: headers.update({"content-type":media,"content-length":str(len(data))})
    try:
        c.request(method,path,body=data,headers=headers);r=c.getresponse();b=r.read(4097)
        assert len(b)<=4096
        return r.status,b
    finally:c.close()
def api(a,path,obj):
    status,b=raw(a,"POST",path,json.dumps(obj).encode(),"application/json")
    ans=json.loads(b);log("rag",actor=a,path=path,status=status,ok=ans.get("ok"),hits=len(ans.get("hits",[])),code=ans.get("code"))
    assert ans["ok"] and ans["contractFingerprint"]==FP,(status,ans)
    return ans
def put(a,data):
    status,b=raw(a,"POST","/objects/put",data,"text/plain")
    assert status==201,(status,b);j=json.loads(b);id=j["id"];assert str(uuid.UUID(id))==id
    objects.append(id);log("put",actor=a,id=id,bytes=len(data),digest=sha(data));return id
def get(a,id):
    status,b=raw(a,"GET","/objects/"+id)
    log("get",actor=a,id=id,status=status,bytes=len(b) if status==200 else 0)
    if status!=200:raise Refused("OBJECT_DENIED")
    return b
def cleanup(id):
    s,b=raw("A","DELETE","/objects/"+id);assert s==204
    s,b=raw("A","GET","/objects/"+id);assert s==404
    log("object_clean",id=id)
class Refused(Exception):pass
def mk(a):return connect(U,TOK[a],FP,timeout=6)
def row(a,res,id,fields):
    rows=mk(a).read({"read":res,"select":fields,"filter":[{"field":"id","op":"eq","value":str(id)}]})
    if len(rows)!=1:raise Refused("SCOPE")
    return rows[0]
def work(a,id):
    return row(a,"Work",id,["id","session","epoch","sourceObject","sourceDoc","sourceDigest","state","artifact","code"])
def fresh(a,w):
    s=row(a,"WorkSession",w["session"],["id","epoch","active"])
    if not s["active"] or s["epoch"]!=w["epoch"]:raise Refused("SESSION_STALE")
def source(a,w,query):
    data=get(a,w["sourceObject"])
    if sha(data)!=w["sourceDigest"]:raise Refused("OBJECT_STALE")
    result=api(a,"/rag/search",{"corpus":"manuals","query":query,"topK":2,"minScore":0.99})
    hits=[h for h in result["hits"] if h["citation"]["documentId"]==w["sourceDoc"] and h["citation"]["source"]=="object:"+w["sourceObject"]]
    if len(hits)!=1 or sha(hits[0]["text"].encode())!=w["sourceDigest"]:raise Refused("SOURCE_STALE")
    log("source_check",actor=a,doc=w["sourceDoc"],sourceObject=w["sourceObject"],digest=w["sourceDigest"],chunk=hits[0]["citation"]["chunkIndex"],score=hits[0]["score"])
    return hits[0]
def change(a,id,transition,key,values=None):
    req={"apply":"Work."+transition,"target":{"ids":[str(id)]}}
    if values is not None:req["values"]=values
    v=mk(a).apply(req,key=key);log("work_transition",actor=a,id=id,transition=transition,result=v);return v
def prepare(sid,doc,text):
    id=put("A",text.encode())
    api("A","/rag/index",{"corpus":"manuals","documentId":doc,"source":"object:"+id,"text":text})
    v=mk("A").create("Work",{"owner":"1","session":str(sid),"epoch":1,"sourceObject":id,"sourceDoc":doc,"sourceDigest":sha(text.encode()),"state":"READY"},key="prepare-"+doc)
    assert v["ok"];wid=v["created"][0]["id"];log("prepared",id=wid,sourceObject=id,doc=doc)
    return wid
def stream(mode,source_digest):
    c=http.client.HTTPConnection("127.0.0.1",57493,timeout=6)
    try:
        data=json.dumps({"mode":mode,"sourceDigest":source_digest}).encode()
        c.request("POST","/stream",body=data,headers={"authorization":"Bearer "+STREAM,"content-type":"application/json"})
        r=c.getresponse();assert r.status==200 and "text/event-stream" in r.getheader("content-type")
        chunks=[];done=False;total=0
        while True:
            line=r.readline(257)
            if not line:break
            total+=len(line);assert total<=256 and len(line)<=128
            if line==b"\n":continue
            assert not done and line.startswith(b"data: ")
            x=json.loads(line[6:])
            if x=={"done":True}:done=True;continue
            assert set(x)=={"seq","text"} and x["seq"]==len(chunks)+1 and isinstance(x["text"],str)
            chunks.append(x["text"])
        assert done and len(chunks)==2
        return "".join(chunks).encode()
    finally:c.close()
def run_work(a,id,query,mode):
    w=work(a,id);fresh(a,w);source(a,w,query)
    assert change(a,id,"begin",mode+"-begin")["ok"]
    handle=None
    try:
        output=stream(mode,w["sourceDigest"])
        w=work(a,id);fresh(a,w);source(a,w,query)
        handle=put(a,output)
        if not change(a,id,"finish",mode+"-finish",{"artifact":handle})["ok"]:raise Refused("FINISH_REFUSED")
        log("complete",id=id,handle=handle,digest=sha(output));return handle
    except Refused as e:
        if handle is not None:cleanup(handle)
        assert change(a,id,"fail",mode+"-fail",{"code":str(e)})["ok"]
        log("refused",id=id,code=str(e));return None
def fetch_result(a,id):
    w=work(a,id);fresh(a,w)
    if w["state"]!="COMPLETE" or not w["artifact"]: raise Refused("NOT_COMPLETE")
    return get(a,w["artifact"])
def refuse(fn,code):
    try:fn();raise AssertionError("expected refusal")
    except Refused as e:assert str(e)==code;log("expected_refusal",code=code)
server=ThreadingHTTPServer(("127.0.0.1",57493),Provider);threading.Thread(target=server.serve_forever,daemon=True).start()
try:
    good=prepare(10,"doc-alpha","alpha fixture source")
    before=len(provider);refuse(lambda:run_work("B",good,"alpha","positive"),"SCOPE");assert len(provider)==before
    assert not change("B",good,"begin","foreign-native-begin")["ok"]
    assert not api("B","/rag/search",{"corpus":"manuals","query":"alpha","topK":2})["hits"]
    artifact=run_work("A",good,"alpha","positive");assert artifact
    assert fetch_result("A",good)==b"fixture-result"
    refuse(lambda:fetch_result("B",good),"SCOPE");refuse(lambda:get("B",artifact),"OBJECT_DENIED")
    for sid,doc,text,mode,code in [(11,"doc-session","beta session fixture","session-stale","SESSION_STALE"),(12,"doc-source","beta source fixture","source-stale","SOURCE_STALE")]:
        wid=prepare(sid,doc,text)
        # prior beta document is removed after its scenario, so exact one matching hit expected
        entered.clear();release.clear();result=[]
        def execute():
            try: result.append(run_work("A",wid,"beta",mode))
            except BaseException as e:result.append(e)
        th=threading.Thread(target=execute);th.start();assert entered.wait(5)
        before_put=len(objects)
        if mode=="session-stale":
            r=mk("A").apply({"apply":"WorkSession.revoke","target":{"ids":[str(sid)]}},key="revoke-session");assert r["ok"];log("session_revoke",result=r)
            refused=change("A",wid,"finish","revoked-native-finish",{"artifact":"fixture-refused-handle"});assert not refused["ok"] and refused.get("code")=="WIRE.FORBIDDEN",refused
        else:api("A","/rag/delete",{"corpus":"manuals","documentId":doc})
        release.set();th.join(7);assert not th.is_alive() and result==[None],result
        w=work("A",wid);assert w["state"]=="FAILED" and w["artifact"] is None and w["code"]==code
        assert len(objects)==before_put
        refuse(lambda:fetch_result("B",wid),"SCOPE")
        if mode=="session-stale":
            refuse(lambda:fetch_result("A",wid),"SESSION_STALE")
            api("A","/rag/delete",{"corpus":"manuals","documentId":doc})
        else:refuse(lambda:fetch_result("A",wid),"NOT_COMPLETE")
    assert len(objects)==4 and [x for x in provider if x[0]=="stream"]==[("stream","positive"),("stream","session-stale"),("stream","source-stale")]
    api("A","/rag/delete",{"corpus":"manuals","documentId":"doc-alpha"})
    for id in objects:cleanup(id)
    log("PASS",provider_counts=provider,objects=len(objects))
finally:
    release.set();server.shutdown();server.server_close()
