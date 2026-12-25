"""Synthetic G06 FastAPI ASGI baseline, NOT production authentication or API parity."""
from contextlib import contextmanager
from hashlib import sha256
import json
import sqlite3
from threading import RLock
from typing import Annotated, Literal

from fastapi import FastAPI, Depends, Header, HTTPException
from pydantic import BaseModel, ConfigDict, Field

ADMIN = {"OWNER", "ADMIN"}
WRITER = ADMIN | {"MEMBER"}
# Provider-free, fixture-only principal map. Role and tenant are fetched from DB;
# no actor/org/role header or caller ID is trusted as principal.
PRINCIPALS = {f"Bearer fixture:{name}": i for i, name in enumerate(("alice","bob","vera","carol","dave"),1)}

class Strict(BaseModel):
    model_config = ConfigDict(extra="forbid", strict=True)

class ProjectInput(Strict):
    org: int
    name: Annotated[str, Field(min_length=1,max_length=100)]
    owner: int
    status: Literal["ACTIVE"]
    version: Literal[0]

class TaskInput(Strict):
    org: int
    project: int
    title: Annotated[str, Field(min_length=1,max_length=200)]
    description: str | None = None
    assignee: int | None = None
    creator: int
    status: Literal["TODO"]
    priority: Annotated[int, Field(ge=1,le=5)]
    version: Literal[0]

class EditInput(Strict):
    version: Annotated[int, Field(ge=0,le=1000000)]
    title: Annotated[str, Field(min_length=1,max_length=200)] | None = None
    description: str | None = None
    assignee: int | None = None
    priority: Annotated[int, Field(ge=1,le=5)] | None = None

def fail(status,code): raise HTTPException(status_code=status,detail={"code":code})

def make_baseline():
    db=sqlite3.connect(":memory:",isolation_level=None,check_same_thread=False)
    db.row_factory=sqlite3.Row
    db.executescript("""
      PRAGMA foreign_keys=ON;
      CREATE TABLE org(id INTEGER PRIMARY KEY,name TEXT NOT NULL);
      CREATE TABLE member(id INTEGER PRIMARY KEY,org INTEGER NOT NULL REFERENCES org(id),name TEXT,email TEXT,role TEXT);
      CREATE TABLE project(id INTEGER PRIMARY KEY,org INTEGER NOT NULL REFERENCES org(id),name TEXT,status TEXT,owner INTEGER REFERENCES member(id),version INTEGER);
      CREATE TABLE task(id INTEGER PRIMARY KEY,org INTEGER NOT NULL REFERENCES org(id),project INTEGER REFERENCES project(id),title TEXT NOT NULL,description TEXT,assignee INTEGER REFERENCES member(id),creator INTEGER REFERENCES member(id),status TEXT,priority INTEGER,version INTEGER);
      CREATE TABLE receipt(actor INTEGER REFERENCES member(id),key TEXT NOT NULL,request_digest TEXT NOT NULL,result TEXT NOT NULL,PRIMARY KEY(actor,key));
      INSERT INTO org VALUES(1,'Acme'),(2,'Globex');
      INSERT INTO member VALUES(1,1,'Alice','alice@acme.test','OWNER'),(2,1,'Bob','bob@acme.test','MEMBER'),(3,1,'Vera','vera@acme.test','VIEWER'),(4,2,'Carol','carol@globex.test','ADMIN'),(5,2,'Dave','dave@globex.test','MEMBER');
      INSERT INTO project VALUES(1,2,'Globex roadmap','ACTIVE',4,0);
      INSERT INTO task VALUES(1,2,1,'globex-secret-task','confidential',5,4,'TODO',3,0);
    """)
    lock=RLock()
    app=FastAPI()
    @contextmanager
    def write():
        with lock:
            db.execute("BEGIN IMMEDIATE")
            try:
                yield
                db.execute("COMMIT")
            except BaseException:
                db.execute("ROLLBACK")
                raise
    def principal(authorization: Annotated[str | None, Header()] = None):
        i=PRINCIPALS.get(authorization)
        if i is None: fail(401,"UNAUTHENTICATED")
        with lock:
            result=db.execute("SELECT id,org,role FROM member WHERE id=?",(i,)).fetchone()
        if result is None: fail(401,"UNAUTHENTICATED")
        return dict(result)
    Actor=Annotated[dict,Depends(principal)]
    def visible_member(i, a):
        return db.execute("SELECT id FROM member WHERE id=? AND org=?",(i,a["org"])).fetchone() is not None
    def writer(a):
        if a["role"] not in WRITER: fail(403,"FORBIDDEN")
    @app.get("/orgs")
    def orgs(a: Actor):
        with lock: return [dict(x) for x in db.execute("SELECT id,name FROM org WHERE id=?",(a["org"],))]
    @app.get("/users")
    def users(a: Actor):
        with lock:
            return [dict(x) for x in db.execute("SELECT id,name,CASE WHEN id=? OR ? IN ('OWNER','ADMIN') THEN email ELSE NULL END email FROM member WHERE org=? ORDER BY id",(a["id"],a["role"],a["org"]))]
    @app.get("/tasks")
    def tasks(a: Actor, task_id: int | None = None):
        with lock:
            return [dict(x) for x in db.execute("SELECT id,title,description,assignee,priority,version FROM task WHERE org=? AND (? IS NULL OR id=?) ORDER BY id",(a["org"],task_id,task_id))]
    @app.post("/projects")
    def create_project(body: ProjectInput,a: Actor):
        with write():
            if body.org!=a["org"] or body.owner!=a["id"] or a["role"] not in ADMIN: fail(403,"FORBIDDEN")
            cur=db.execute("INSERT INTO project(org,name,status,owner,version) VALUES(?,?,?,?,?)",(body.org,body.name,body.status,body.owner,body.version))
            return {"id":cur.lastrowid}
    @app.post("/tasks")
    def create_task(body: TaskInput,a: Actor):
        with write():
            writer(a)
            if body.org!=a["org"] or body.creator!=a["id"]: fail(403,"FORBIDDEN")
            if db.execute("SELECT id FROM project WHERE id=? AND org=?",(body.project,a["org"])).fetchone() is None: fail(404,"MISSING_TARGET")
            if body.assignee is not None and not visible_member(body.assignee,a): fail(404,"MISSING_TARGET")
            cur=db.execute("INSERT INTO task(org,project,title,description,assignee,creator,status,priority,version) VALUES(?,?,?,?,?,?,?,?,?)",(body.org,body.project,body.title,body.description,body.assignee,body.creator,body.status,body.priority,body.version))
            return {"id":cur.lastrowid}
    @app.patch("/tasks/{task_id}")
    def edit(task_id: int,body: EditInput,a: Actor,idempotency_key: Annotated[str | None, Header()] = None):
        patch=body.model_dump(exclude_unset=True,exclude={"version"})
        if not patch or any(k in patch and patch[k] is None for k in ("title","priority")): fail(422,"INVALID")
        if idempotency_key is not None and not (1<=len(idempotency_key)<=100): fail(422,"INVALID")
        digest=sha256(json.dumps([task_id,body.version,patch],sort_keys=True,separators=(",",":")).encode()).hexdigest()
        with write():
            row=db.execute("SELECT * FROM task WHERE id=? AND org=?",(task_id,a["org"])).fetchone()
            if row is None: fail(404,"MISSING_TARGET")
            writer(a)
            if a["id"] not in (row["creator"],row["assignee"]) and a["role"] not in ADMIN: fail(403,"FORBIDDEN")
            if "assignee" in patch and patch["assignee"] is not None and not visible_member(patch["assignee"],a): fail(404,"MISSING_TARGET")
            if idempotency_key:
                rec=db.execute("SELECT request_digest,result FROM receipt WHERE actor=? AND key=?",(a["id"],idempotency_key)).fetchone()
                if rec:
                    if rec["request_digest"]!=digest: fail(409,"KEY_CONFLICT")
                    return {**json.loads(rec["result"]),"replayed":True}
            if row["status"]=="DONE": fail(409,"STATE")
            if row["version"]!=body.version: fail(409,"CONFLICT")
            vals={name:patch.get(name,row[name]) for name in ("title","description","assignee","priority")}
            cur=db.execute("UPDATE task SET title=?,description=?,assignee=?,priority=?,version=version+1 WHERE id=? AND org=? AND version=?",(vals["title"],vals["description"],vals["assignee"],vals["priority"],task_id,a["org"],body.version))
            if cur.rowcount!=1: fail(409,"CONFLICT")
            result={"id":task_id,"version":body.version+1,"replayed":False}
            if idempotency_key:
                db.execute("INSERT INTO receipt VALUES(?,?,?,?)",(a["id"],idempotency_key,digest,json.dumps(result,sort_keys=True)))
            return result
    def oracle():
        with lock:
            # Full business rows (ordered) & receipt count. Independent contract
            # expectations are in cases.json; no response-derived expected state.
            return {"orgs":[dict(r) for r in db.execute("SELECT * FROM org ORDER BY id")],
                    "users":[dict(r) for r in db.execute("SELECT * FROM member ORDER BY id")],
                    "projects":[dict(r) for r in db.execute("SELECT * FROM project ORDER BY id")],
                    "tasks":[dict(r) for r in db.execute("SELECT * FROM task ORDER BY id")],
                    "receipts":db.execute("SELECT count(*) FROM receipt").fetchone()[0]}
    return app,oracle,db.close
