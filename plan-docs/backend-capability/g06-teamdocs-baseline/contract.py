"""Independent expected-state contract; normalized Teamdocs D1-D10 representative operations."""
import copy,json
from pathlib import Path
PINS={"basis":"3af20bff90e8e179f794501f7a6ae7682d868e06","teamdocs.aip":"9fd5c875f444f7fb0212f055f1b25dfd3151c0ce","scenario.ts":"d50b7b88a96480d75ab14d87b27245ed27cf79dc","seed.sql":"57d896b20fb02d58a5e1cb5f57ceb3c4a8fabf9a"}
def doc(id,org,owner,title,body,note,state="DRAFT",version=0):return dict(id=id,org=org,owner=owner,title=title,body=body,internalNote=note,state=state,version=version)
def member(id,org,user,role):return dict(id=id,org=org,user=user,role=role)
def share(id,doc,grantee,grant):return dict(id=id,doc=doc,grantee=grantee,grant=grant)
def seed():
    return {"users":[dict(id=i,name=n,email=n.lower()+"@example.test") for i,n in enumerate(["Ann","Ben","Cat","Dan","Eve","Fay"],1)],
       "orgs":[dict(id=1,name="Acme"),dict(id=2,name="Beta")],
       "memberships":[member(i,o,u,r) for i,o,u,r in [(1,1,1,"OWNER"),(2,1,3,"ADMIN"),(3,1,2,"MEMBER"),(4,1,6,"MEMBER"),(5,2,4,"OWNER"),(6,2,1,"MEMBER"),(7,2,5,"MEMBER")]],
       "docs":[doc(1,2,4,"beta-draft","only dan and beta admins","beta-secret-note"),doc(2,2,4,"beta-public","all beta members","beta-public-note","PUBLISHED")],"shares":[]}
def cases():
    out=[]
    def add(id,source,actor,method,path,status,body,effect=None,**kw):out.append(dict(id=id,source=source,actor=actor,method=method,path=path,status=status,body=body,effect=effect,**kw))
    def read(id,source,actor,path,body):add(id,source,actor,"GET",path,200,body)
    def deny(id,source,actor,method,path,status,code,**kw):add(id,source,actor,method,path,status,{"detail":{"code":code}},**kw)
    def create(id,src,actor,path,table,row):
        body={k:v for k,v in row.items() if k!="id"};add(id,src,actor,"POST",path,200,{"id":row["id"]},{"append":table,"row":row},json=body)
    def change(id,src,actor,path,table,pk,updates,body=None):
        add(id,src,actor,"POST",path,200,{"id":pk},{"patch":table,"id":pk,"set":updates},**({"json":body} if body is not None else {}))
    def delete(id,src,actor,path,table,pk):add(id,src,actor,"POST",path,200,{"id":pk},{"delete":table,"id":pk})
    def getdoc(id,src,actor,pk,row,masked=False,editors=0):
        if row is None:read(id,src,actor,f"/docs?id={pk}",[]);return
        result=dict(row);result["internalNote"]=None if masked else row["internalNote"];result["editorCount"]=editors
        read(id,src,actor,f"/docs?id={pk}",[result])
    for actor,names in [("ann",[1,2]),("ben",[1]),("eve",[2]),("dan",[2])]:
        read("orgs-"+actor,"D1",actor,"/orgs",[dict(id=i,name=["Acme","Beta"][i-1]) for i in names])
    create("admin-add-member","D2","cat","/memberships","memberships",member(8,1,5,"MEMBER"))
    for id,actor,org,user,role in [("admin-add-admin","cat",1,4,"ADMIN"),("member-add","ben",1,4,"MEMBER"),("foreign-add","cat",2,4,"MEMBER")]:
        deny(id,"D2",actor,"POST","/memberships",403,"FORBIDDEN",json=dict(org=org,user=user,role=role))
    deny("admin-promote","D2","cat","POST","/memberships/8/promote",403,"FORBIDDEN")
    change("owner-promote","D2","ann","/memberships/8/promote","memberships",8,{"role":"ADMIN"})
    deny("remove-admin-row","D2","cat","POST","/memberships/8/remove",409,"INVALID_STATE")
    d3=doc(3,1,2,"ben-draft","wip","ben-private")
    create("draft-create","D3","ben","/docs","docs",d3)
    for actor in ("ben","cat","ann"):getdoc("draft-visible-"+actor,"D3",actor,3,d3)
    for actor in ("fay","dan"):getdoc("draft-hidden-"+actor,"D3",actor,3,None)
    change("draft-publish","D3","ben","/docs/3/publish","docs",3,dict(state="PUBLISHED",version=1))
    d3pub={**d3,"state":"PUBLISHED","version":1}
    getdoc("published-member","D3","fay",3,d3pub,True)
    getdoc("published-foreign","D3","dan",3,None)
    deny("member-unpublish","D3","fay","POST","/docs/3/unpublish",403,"FORBIDDEN")
    change("admin-unpublish","D3","cat","/docs/3/unpublish","docs",3,dict(state="DRAFT",version=2))
    getdoc("beta-public-ann","D4","ann",2,seed()["docs"][1],True)
    getdoc("beta-draft-ann","D4","ann",1,None)
    deny("cross-role-edit","D4","ann","POST","/docs/1/edit",404,"MISSING_TARGET",json=dict(version=0,title="pwn"))
    deny("cross-role-unpublish","D4","ann","POST","/docs/2/unpublish",403,"FORBIDDEN")
    create("beta-member-create","D4","ann","/docs","docs",doc(4,2,1,"ann-in-beta","x",None))
    for id,actor,owner,title in [("forged-owner","ann",4,"as-dan"),("outsider-create","fay",6,"fay-in-beta")]:
        deny(id,"D4",actor,"POST","/docs",403,"FORBIDDEN",json={k:v for k,v in doc(9,2,owner,title,"x",None).items() if k!="id"})
    d5=doc(5,1,2,"ben-shared","v0","ben-only")
    create("share-draft-create","D5","ben","/docs","docs",d5)
    getdoc("pre-share-invisible","D5","fay",5,None)
    create("view-share-create","D5","ben","/shares","shares",share(1,5,6,"VIEW"))
    read("view-grant-value","D5","ben","/shares?doc=5",[share(1,5,6,"VIEW")])
    getdoc("view-share-readable","D5","fay",5,d5,True)
    deny("view-edit","D5","fay","POST","/docs/5/edit",403,"FORBIDDEN",json=dict(version=0,title="fay-edit"))
    change("upgrade-edit","D5","ben","/shares/1/regrant","shares",1,dict(grant="EDIT"),dict(grant="EDIT"))
    read("edit-grant-value","D5","ben","/shares?doc=5",[share(1,5,6,"EDIT")])
    change("share-edit","D5","fay","/docs/5/edit","docs",5,dict(title="ben-shared v1",version=1),dict(version=0,title="ben-shared v1"))
    d5={**d5,"title":"ben-shared v1","version":1}
    deny("stale-owner","D5","ben","POST","/docs/5/edit",409,"CONFLICT",json=dict(version=0,title="stale"))
    for id,a,g,r in [("cross-share","ben",4,"VIEW"),("reshare","fay",3,"EDIT"),("self-share","ben",2,"EDIT")]:
        deny(id,"D5",a,"POST","/shares",403,"FORBIDDEN",json=dict(doc=5,grantee=g,grant=r))
    delete("share-revoke","D5","ben","/shares/1/revoke","shares",1)
    getdoc("revoked-read","D5","fay",5,None)
    deny("revoked-edit","D5","fay","POST","/docs/5/edit",404,"MISSING_TARGET",json=dict(version=1,title="late"))
    for actor in ("ben","cat"):getdoc("note-"+actor,"D6",actor,5,d5)
    create("edit-share-again","D6","ben","/shares","shares",share(2,5,6,"EDIT"))
    getdoc("edit-share-note-masked","D6","fay",5,d5,True,1)
    deny("editor-annotate","D6","fay","POST","/docs/5/annotate",403,"FORBIDDEN",json=dict(version=1,internalNote="fay-writes"))
    change("admin-annotate","D6","cat","/docs/5/annotate","docs",5,dict(internalNote="admin-note",version=2),dict(version=1,internalNote="admin-note"))
    d5={**d5,"internalNote":"admin-note","version":2}
    getdoc("owner-sees-note","D6","ben",5,d5,False,1)
    read("email-mask","D6","fay","/users",[dict(id=i,email="fay@example.test" if i==6 else None) for i in range(1,7)])
    def detail(id,src,actor,row,editors,shares):
        read(id,src,actor,f"/docs/{row['id']}/detail",dict(id=row["id"],title=row["title"],editorCount=editors,owner={"id":row["owner"],"name":["Ann","Ben","Cat","Dan","Eve","Fay"][row["owner"]-1]},shares=shares))
    detail("owner-detail","D7","ben",d5,1,[share(2,5,6,"EDIT")])
    detail("grantee-detail","D7","fay",d5,1,[share(2,5,6,"EDIT")])
    getdoc("no-leaked-aggregate","D7","fay",3,None)
    create("second-edit-share","D7","ben","/shares","shares",share(3,5,3,"EDIT"))
    detail("owner-two-editors","D7","ben",d5,2,[share(2,5,6,"EDIT"),share(3,5,3,"EDIT")])
    detail("grantee-own-share-only","D7","fay",d5,2,[share(2,5,6,"EDIT")])
    delete("fay-leave","D8","fay","/memberships/4/leave","memberships",4)
    getdoc("left-read-hidden","D8","fay",5,None)
    read("left-shares-hidden","D8","fay","/shares?doc=5",[])
    read("owner-stored-shares","D8","ben","/shares?doc=5",[share(2,5,6,"EDIT"),share(3,5,3,"EDIT")])
    deny("left-edit","D8","fay","POST","/docs/5/edit",404,"MISSING_TARGET",json=dict(version=3,title="after-leave"))
    delete("ben-leave","D8","ben","/memberships/3/leave","memberships",3)
    deny("other-leave","D8","cat","POST","/memberships/7/leave",404,"MISSING_TARGET")
    d6=doc(6,2,4,"beta-revocation","private","beta-only")
    create("beta-revoke-draft","D9","dan","/docs","docs",d6)
    create("beta-revoke-share","D9","dan","/shares","shares",share(4,6,5,"EDIT"))
    getdoc("eve-cross-org-note-mask","D9","eve",6,d6,True,1)
    change("eve-edit-before-removal","D9","eve","/docs/6/edit","docs",6,dict(title="beta-revocation-v1",version=1),dict(version=0,title="beta-revocation-v1"))
    d6={**d6,"title":"beta-revocation-v1","version":1}
    delete("beta-remove-eve","D9","dan","/memberships/7/remove","memberships",7)
    getdoc("removed-doc-hidden","D9","eve",6,None)
    read("removed-share-hidden","D9","eve","/shares?doc=6",[])
    deny("removed-edit","D9","eve","POST","/docs/6/edit",404,"MISSING_TARGET",json=dict(version=1,title="late-beta-edit"))
    getdoc("retained-acme-admin","D9","eve",5,d5,False,2)
    getdoc("beta-public-removed","D9","eve",2,None)
    getdoc("beta-owner-retained","D9","dan",6,d6,False,1)
    d7=doc(7,2,4,"beta-downgrade","private","secret")
    create("downgrade-draft","D10","dan","/docs","docs",d7)
    create("downgrade-edit-grant","D10","dan","/shares","shares",share(5,7,1,"EDIT"))
    change("downgrade-edit-before","D10","ann","/docs/7/edit","docs",7,dict(body="edited",version=1),dict(version=0,body="edited"))
    d7={**d7,"body":"edited","version":1}
    change("downgrade-view","D10","dan","/shares/5/regrant","shares",5,dict(grant="VIEW"),dict(grant="VIEW"))
    deny("downgrade-edit-denied","D10","ann","POST","/docs/7/edit",403,"FORBIDDEN",json=dict(version=1,body="forbidden"))
    getdoc("downgrade-still-readable","D10","ann",7,d7,True,0)
    read("downgrade-grant-value","D10","dan","/shares?doc=7",[share(5,7,1,"VIEW")])
    return out
CASES=cases(); IDS=tuple(c["id"] for c in CASES)
def effect(state,e):
    s=copy.deepcopy(state)
    if e is None:return s
    if "append" in e:s[e["append"]].append(e["row"])
    elif "patch" in e:
        for r in s[e["patch"]]:
            if r["id"]==e["id"]:r.update(e["set"])
    elif "delete" in e:s[e["delete"]]=[r for r in s[e["delete"]] if r["id"]!=e["id"]]
    else:raise AssertionError(e)
    return s
def run(request,oracle,selected=CASES):
    assert tuple(c["id"] for c in selected)==IDS and len(set(IDS))==len(IDS),"wrong corpus"
    expected=seed();assert oracle()==expected,"seed differs"
    for c in selected:
        status,body=request(c);expected=effect(expected,c["effect"])
        assert status==c["status"],(c["id"],status,c["status"],body)
        assert body==c["body"],(c["id"],body,c["body"])
        assert oracle()==expected,(c["id"],"DB state differs")
        print("PASS",c["id"],"http+body+full-state",flush=True)
    return IDS
if __name__=="__main__":
    Path(__file__).with_name("cases.json").write_text(json.dumps({"pins":PINS,"cases":CASES},indent=2));print(len(CASES))
