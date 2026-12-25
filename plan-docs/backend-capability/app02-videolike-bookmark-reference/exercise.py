import os,json,uuid,time
from aip_sdk import connect,AipError
import binding
U1,U2="http://127.0.0.1:56493","http://127.0.0.1:56494"
actors={x:f"aaaaaaaa-0000-4000-8000-00000000000{i}" for i,x in enumerate("ABCDE",1)}
videos={i:f"bbbbbbbb-0000-4000-8000-00000000000{i}" for i in range(1,5)}
t0=time.monotonic()
def log(event,**kw):print(json.dumps({"event":event,"ms":round((time.monotonic()-t0)*1000),**kw},sort_keys=True),flush=True)
def mk(u,a):return connect(u,os.environ["TOKEN_"+a] if a else None,binding.CONTRACT_FINGERPRINT,timeout=7)
def read(u,a,r):
    return mk(u,a).read({"read":r,"select":["id","created_at"],"sort":[{"field":"id","dir":"asc"}]})
def counts(u,a):
    return {x["id"]:x["likeCount"] for x in mk(u,a).read({"read":"Video","select":["id","likeCount"],"sort":[{"field":"id","dir":"asc"}]})}
def create(u,a,r,video,owner,key):
    try:v=mk(u,a).create(r,{"video":videos[video],"user":actors[owner]},key=key)
    except AipError as e:v={"ok":False,"code":e.code}
    assert v.get("code") not in ("CLIENT.WRITE_UNSETTLED","WIRE.INTERNAL"),v
    log("create",actor=a,resource=r,video=video,key=key,result=v);return v
def remove(u,a,r,id,key):
    try:v=mk(u,a).apply({"apply":r+".remove","target":{"ids":[id]}},key=key)
    except AipError as e:v={"ok":False,"code":e.code}
    assert v.get("code") not in ("CLIENT.WRITE_UNSETTLED","WIRE.INTERNAL"),v
    log("remove",actor=a,resource=r,key=key,result=v);return v
for a in ("A","B","C",None):assert counts(U1,a)=={videos[1]:1,videos[2]:1}
for a in ("D","E"):assert counts(U1,a)=={}
for r in ("VideoLike","VideoBookmark"):
    assert read(U1,"A",r)==[] and len(read(U2,"B",r))==2
    assert read(U1,"C",r)==[] and read(U1,None,r)==[]
    v=create(U1,"A",r,1,"A",r+"-initial")
    assert v["ok"]; ident=v["created"][0]["id"];assert uuid.UUID(ident).version==4
    replay=create(U2,"A",r,1,"A",r+"-initial")
    assert replay["ok"] and replay["replayed"] and replay["created"]==v["created"]
    mismatch=create(U2,"A",r,2,"A",r+"-initial");assert not mismatch["ok"] and mismatch["code"]=="WIRE.IDEMPOTENCY_MISMATCH"
    dup=create(U2,"A",r,1,"A",r+"-duplicate");assert not dup["ok"] and dup["code"]=="WIRE.ALREADY_EXISTS"
    for actor,video,owner,label in [("B",2,"A","foreign"),("C",2,"A","admin-spoof"),("D",1,"D","disabled"),("E",1,"E","null-active"),(None,1,"A","guest"),("A",3,"A","deleted-video"),("A",4,"A","null-video")]:
        assert not create(U2,actor,r,video,owner,r+"-"+label)["ok"]
    assert not remove(U2,"B",r,ident,r+"-foreign-remove")["ok"]
    assert not remove(U2,"C",r,ident,r+"-admin-remove")["ok"]
    assert len(read(U2,"A",r))==1 and len(read(U2,"B",r))==2 and read(U2,"C",r)==[]
    result=remove(U2,"A",r,ident,r+"-remove");assert result["ok"]
    rr=remove(U1,"A",r,ident,r+"-remove");assert rr["ok"] and rr["replayed"]
    assert not remove(U1,"A",r,ident,r+"-remove-new-key")["ok"]
    assert read(U1,"A",r)==[]
    new=create(U2,"A",r,1,"A",r+"-readd");assert new["ok"] and new["created"][0]["id"]!=ident
    second=create(U1,"A",r,2,"A",r+"-second");assert second["ok"]
    own=read(U2,"A",r);assert len(own)==2 and all(row["created_at"] for row in own)
    log("own_created",resource=r,rows=own)
for actor in ("A","B","C",None):assert counts(U2,actor)=={videos[1]:2,videos[2]:2}
assert not remove(U1,"A","Video",videos[2],"video-delete-member")["ok"]
assert remove(U2,"C","Video",videos[2],"video-delete-admin")["ok"]
for actor in ("A","B","C",None):assert counts(U1,actor)=={videos[1]:2}
for r in ("VideoLike","VideoBookmark"):
    assert not create(U1,"C",r,2,"C",r+"-after-delete")["ok"]
    assert len(read(U1,"A",r))==2 and len(read(U1,"B",r))==2
log("PASS")
