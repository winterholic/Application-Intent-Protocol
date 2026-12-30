"""Synthetic, scoped Teamdocs FastAPI adapter using real SQLite transactions."""
from contextlib import contextmanager
from threading import RLock
from typing import Annotated,Literal
import sqlite3
from fastapi import FastAPI,Depends,Header,HTTPException
from pydantic import BaseModel,ConfigDict,Field
PRINCIPALS={"Bearer fixture:"+n:i for i,n in enumerate(("ann","ben","cat","dan","eve","fay"),1)}
def fail(status,code):raise HTTPException(status_code=status,detail={"code":code})
class Strict(BaseModel):model_config=ConfigDict(extra="forbid",strict=True)
class MemberInput(Strict):
    org:int;user:int;role:Literal["OWNER","ADMIN","MEMBER"]
class Draft(Strict):
    org:int;owner:int;title:Annotated[str,Field(min_length=1,max_length=120)];body:Annotated[str,Field(max_length=4000)]
    internalNote:Annotated[str,Field(min_length=1,max_length=500)]|None=None
    state:Literal["DRAFT"];version:Literal[0]
class Edit(Strict):
    version:Annotated[int,Field(ge=0,le=1000000)]
    title:Annotated[str,Field(min_length=1,max_length=120)]|None=None
    body:Annotated[str,Field(max_length=4000)]|None=None
class Annotate(Strict):
    version:Annotated[int,Field(ge=0,le=1000000)]
    internalNote:Annotated[str,Field(min_length=1,max_length=500)]|None
class ShareInput(Strict):
    doc:int;grantee:int;grant:Literal["VIEW","EDIT"]
class GrantInput(Strict):grant:Literal["VIEW","EDIT"]

def make_baseline():
    db=sqlite3.connect(":memory:",isolation_level=None,check_same_thread=False);db.row_factory=sqlite3.Row
    db.executescript("""
      PRAGMA foreign_keys=ON;
      CREATE TABLE user(id INTEGER PRIMARY KEY AUTOINCREMENT,name TEXT NOT NULL,email TEXT NOT NULL);
      CREATE TABLE org(id INTEGER PRIMARY KEY AUTOINCREMENT,name TEXT NOT NULL);
      CREATE TABLE membership(id INTEGER PRIMARY KEY AUTOINCREMENT,org INTEGER NOT NULL REFERENCES org(id),user INTEGER NOT NULL REFERENCES user(id),role TEXT NOT NULL CHECK(role IN ('OWNER','ADMIN','MEMBER')),UNIQUE(org,user));
      CREATE TABLE doc(id INTEGER PRIMARY KEY AUTOINCREMENT,org INTEGER NOT NULL REFERENCES org(id),owner INTEGER NOT NULL REFERENCES user(id),title TEXT NOT NULL,body TEXT NOT NULL,internalNote TEXT,state TEXT NOT NULL CHECK(state IN ('DRAFT','PUBLISHED')),version INTEGER NOT NULL);
      CREATE TABLE doc_share(id INTEGER PRIMARY KEY AUTOINCREMENT,doc INTEGER NOT NULL REFERENCES doc(id),grantee INTEGER NOT NULL REFERENCES user(id),"grant" TEXT NOT NULL CHECK("grant" IN ('VIEW','EDIT')),UNIQUE(doc,grantee));
      INSERT INTO user(name,email) VALUES('Ann','ann@example.test'),('Ben','ben@example.test'),('Cat','cat@example.test'),('Dan','dan@example.test'),('Eve','eve@example.test'),('Fay','fay@example.test');
      INSERT INTO org(name) VALUES('Acme'),('Beta');
      INSERT INTO membership(org,user,role) VALUES(1,1,'OWNER'),(1,3,'ADMIN'),(1,2,'MEMBER'),(1,6,'MEMBER'),(2,4,'OWNER'),(2,1,'MEMBER'),(2,5,'MEMBER');
      INSERT INTO doc(org,owner,title,body,internalNote,state,version) VALUES(2,4,'beta-draft','only dan and beta admins','beta-secret-note','DRAFT',0),(2,4,'beta-public','all beta members','beta-public-note','PUBLISHED',0);
    """)
    lock=RLock();app=FastAPI(docs_url=None,redoc_url=None,openapi_url=None)
    @contextmanager
    def txn():
        with lock:
            db.execute("BEGIN IMMEDIATE")
            try:yield;db.execute("COMMIT")
            except BaseException:db.execute("ROLLBACK");raise
    def principal(authorization:Annotated[str|None,Header()]=None):
        id=PRINCIPALS.get(authorization)
        if id is None:fail(401,"UNAUTHENTICATED")
        return id
    Actor=Annotated[int,Depends(principal)]
    def role(org,user):
        r=db.execute("SELECT role FROM membership WHERE org=? AND user=?",(org,user)).fetchone()
        return r["role"] if r else None
    def admin(org,a):return role(org,a) in ("OWNER","ADMIN")
    def owner_admin(d,a):return d["owner"]==a or admin(d["org"],a)
    def grant(d,a):
        row=db.execute('SELECT "grant" FROM doc_share WHERE doc=? AND grantee=?',(d["id"],a)).fetchone()
        return row["grant"] if row else None
    def canread(d,a):return owner_admin(d,a) or (role(d["org"],a) is not None and (d["state"]=="PUBLISHED" or grant(d,a) is not None))
    def canedit(d,a):return owner_admin(d,a) or (role(d["org"],a) is not None and grant(d,a)=="EDIT")
    def visible_doc(id,a):
        d=db.execute("SELECT * FROM doc WHERE id=?",(id,)).fetchone()
        if d is None or not canread(d,a):fail(404,"MISSING_TARGET")
        return d
    def visible_share(s,d,a):return owner_admin(d,a) or (s["grantee"]==a and role(d["org"],a) is not None)
    def count(d):return db.execute('SELECT count(*) FROM doc_share WHERE doc=? AND "grant"=?',(d["id"],"EDIT")).fetchone()[0]
    @app.get("/orgs")
    def orgs(a:Actor):
        with lock:return [dict(r) for r in db.execute("SELECT o.id,o.name FROM org o JOIN membership m ON m.org=o.id WHERE m.user=? ORDER BY o.id",(a,))]
    @app.get("/users")
    def users(a:Actor):
        with lock:return [dict(r) for r in db.execute("SELECT id,CASE WHEN id=? THEN email ELSE NULL END email FROM user ORDER BY id",(a,))]
    @app.post("/memberships")
    def add_member(b:MemberInput,a:Actor):
        with txn():
            if not admin(b.org,a) or b.role!="MEMBER":fail(403,"FORBIDDEN")
            if db.execute("SELECT 1 FROM user WHERE id=?",(b.user,)).fetchone() is None:fail(404,"MISSING_TARGET")
            if role(b.org,b.user) is not None:fail(409,"ALREADY_EXISTS")
            cur=db.execute("INSERT INTO membership(org,user,role) VALUES(?,?,?)",(b.org,b.user,b.role))
            return {"id":cur.lastrowid}
    @app.post("/memberships/{id}/{action}")
    def membership(id:int,action:Literal["promote","leave","remove"],a:Actor):
        with txn():
            m=db.execute("SELECT * FROM membership WHERE id=?",(id,)).fetchone()
            if m is None or (m["user"]!=a and not admin(m["org"],a)):fail(404,"MISSING_TARGET")
            if action=="promote":
                if role(m["org"],a)!="OWNER":fail(403,"FORBIDDEN")
                if m["role"]!="MEMBER":fail(409,"INVALID_STATE")
                db.execute("UPDATE membership SET role='ADMIN' WHERE id=? AND role='MEMBER'",(id,))
            elif action=="leave":
                if m["user"]!=a:fail(403,"FORBIDDEN")
                if m["role"] not in ("MEMBER","ADMIN"):fail(409,"INVALID_STATE")
                db.execute("DELETE FROM membership WHERE id=?",(id,))
            else:
                if not admin(m["org"],a):fail(403,"FORBIDDEN")
                if m["role"]!="MEMBER":fail(409,"INVALID_STATE")
                db.execute("DELETE FROM membership WHERE id=?",(id,))
            return {"id":id}
    @app.get("/docs")
    def docs(a:Actor,id:int|None=None):
        with lock:
            result=[]
            for d in db.execute("SELECT * FROM doc WHERE (? IS NULL OR id=?) ORDER BY id",(id,id)):
                if canread(d,a):
                    row=dict(d);row["editorCount"]=count(d)
                    if not owner_admin(d,a):row["internalNote"]=None
                    result.append(row)
            return result
    @app.post("/docs")
    def create_doc(b:Draft,a:Actor):
        with txn():
            if b.owner!=a or role(b.org,a) is None:fail(403,"FORBIDDEN")
            cur=db.execute("INSERT INTO doc(org,owner,title,body,internalNote,state,version) VALUES(?,?,?,?,?,?,?)",(b.org,b.owner,b.title,b.body,b.internalNote,b.state,b.version))
            return {"id":cur.lastrowid}
    @app.post("/docs/{id}/publish")
    def publish(id:int,a:Actor):
        with txn():
            d=visible_doc(id,a)
            if not owner_admin(d,a):fail(403,"FORBIDDEN")
            if d["state"]!="DRAFT":fail(409,"INVALID_STATE")
            db.execute("UPDATE doc SET state='PUBLISHED',version=version+1 WHERE id=? AND state='DRAFT'",(id,))
            return {"id":id}
    @app.post("/docs/{id}/unpublish")
    def unpublish(id:int,a:Actor):
        with txn():
            d=visible_doc(id,a)
            if not admin(d["org"],a):fail(403,"FORBIDDEN")
            if d["state"]!="PUBLISHED":fail(409,"INVALID_STATE")
            db.execute("UPDATE doc SET state='DRAFT',version=version+1 WHERE id=? AND state='PUBLISHED'",(id,))
            return {"id":id}
    @app.post("/docs/{id}/edit")
    def edit(id:int,b:Edit,a:Actor):
        patch=b.model_dump(exclude_unset=True,exclude={"version"})
        if not patch or any(v is None for v in patch.values()):fail(422,"INVALID")
        with txn():
            d=visible_doc(id,a)
            if not canedit(d,a):fail(403,"FORBIDDEN")
            if db.execute("UPDATE doc SET title=?,body=?,version=version+1 WHERE id=? AND version=?",(patch.get("title",d["title"]),patch.get("body",d["body"]),id,b.version)).rowcount!=1:fail(409,"CONFLICT")
            return {"id":id}
    @app.post("/docs/{id}/annotate")
    def annotate(id:int,b:Annotate,a:Actor):
        with txn():
            d=visible_doc(id,a)
            if not owner_admin(d,a):fail(403,"FORBIDDEN")
            if db.execute("UPDATE doc SET internalNote=?,version=version+1 WHERE id=? AND version=?",(b.internalNote,id,b.version)).rowcount!=1:fail(409,"CONFLICT")
            return {"id":id}
    @app.get("/shares")
    def shares(a:Actor,doc:int):
        with lock:
            d=db.execute("SELECT * FROM doc WHERE id=?",(doc,)).fetchone()
            if d is None:return []
            return [dict(s) for s in db.execute("SELECT * FROM doc_share WHERE doc=? ORDER BY id",(doc,)) if visible_share(s,d,a)]
    @app.post("/shares")
    def create_share(b:ShareInput,a:Actor):
        with txn():
            d=visible_doc(b.doc,a)
            if not owner_admin(d,a) or b.grantee==a or role(d["org"],b.grantee) is None:fail(403,"FORBIDDEN")
            if grant(d,b.grantee) is not None:fail(409,"ALREADY_EXISTS")
            cur=db.execute('INSERT INTO doc_share(doc,grantee,"grant") VALUES(?,?,?)',(b.doc,b.grantee,b.grant))
            return {"id":cur.lastrowid}
    def share_target(id,a):
        s=db.execute("SELECT * FROM doc_share WHERE id=?",(id,)).fetchone()
        if s is None:fail(404,"MISSING_TARGET")
        d=db.execute("SELECT * FROM doc WHERE id=?",(s["doc"],)).fetchone()
        if not visible_share(s,d,a):fail(404,"MISSING_TARGET")
        if not owner_admin(d,a):fail(403,"FORBIDDEN")
        return s
    @app.post("/shares/{id}/regrant")
    def regrant(id:int,b:GrantInput,a:Actor):
        with txn():
            share_target(id,a);db.execute('UPDATE doc_share SET "grant"=? WHERE id=?',(b.grant,id));return {"id":id}
    @app.post("/shares/{id}/revoke")
    def revoke(id:int,a:Actor):
        with txn():
            share_target(id,a);db.execute("DELETE FROM doc_share WHERE id=?",(id,));return {"id":id}
    @app.get("/docs/{id}/detail")
    def detail(id:int,a:Actor):
        with lock:
            d=visible_doc(id,a)
            o=dict(db.execute("SELECT id,name FROM user WHERE id=?",(d["owner"],)).fetchone())
            children=[dict(s) for s in db.execute("SELECT * FROM doc_share WHERE doc=? ORDER BY id",(id,)) if visible_share(s,d,a)]
            return {"id":id,"title":d["title"],"editorCount":count(d),"owner":o,"shares":children}
    def oracle():
        with lock:
            return {key:[dict(r) for r in db.execute("SELECT * FROM "+table+" ORDER BY id")]
                    for table,key in (("user","users"),("org","orgs"),("membership","memberships"),("doc","docs"),("doc_share","shares"))}
    return app,oracle,db.close
