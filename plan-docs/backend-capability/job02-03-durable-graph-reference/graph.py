"""Offline Alternative B workflow persistence reference. No AIP integration or worker dispatch.
All authority and clock inputs are trusted synthetic fixture metadata, not client credentials.
"""
import hashlib
import json
import os
import re
import sqlite3
from contextlib import contextmanager

NAME = re.compile(r"[a-zA-Z][a-zA-Z0-9_-]{0,63}\Z")
DIGEST = re.compile(r"[0-9a-f]{64}\Z")
OCCUPIED = ("RUNNING", "CANCEL_REQUESTED", "UNKNOWN")
TERMINAL = ("SUCCEEDED", "FAILED", "CANCELLED")
MAX_INT = 2**53-1

class Refused(ValueError):
    pass

def check(p, code):
    if not p:
        raise Refused(code)

def canon(v):
    return json.dumps(v,sort_keys=True,separators=(",",":"),ensure_ascii=True,allow_nan=False)

def digest(v):
    return hashlib.sha256(canon(v).encode()).hexdigest()

def boundedint(v,lo=0,hi=MAX_INT):
    return type(v) is int and lo<=v<=hi

def named(v):
    return type(v) is str and NAME.fullmatch(v) is not None

def hashed(v):
    return type(v) is str and DIGEST.fullmatch(v) is not None

def graph(steps,cap):
    check(type(steps) is dict and 1<=len(steps)<=64 and boundedint(cap,1,16),"graph_shape")
    check(all(named(k) for k in steps),"step_name")
    for deps in steps.values():
        check(type(deps) is list and all(named(d) and d in steps for d in deps),"dependency")
        check(len(deps)==len(set(deps)),"duplicate_dependency")
    check(sum(map(len,steps.values()))<=256,"edge_limit")
    remaining=set(steps);order=[]
    while remaining:
        ready=sorted(k for k in remaining if set(steps[k])<=set(order))
        check(ready,"cycle")
        order.extend(ready);remaining.difference_update(ready)
    return {"schema":"synthetic-i53-v1","policy":"all-success-independent","cap":cap,
            "steps":{k:sorted(steps[k]) for k in sorted(steps)},"order":order}

SCHEMA = """
CREATE TABLE IF NOT EXISTS defs(id TEXT PRIMARY KEY, hash TEXT NOT NULL, body TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS flows(id TEXT PRIMARY KEY, def_id TEXT NOT NULL REFERENCES defs(id),
  def_hash TEXT NOT NULL, authority TEXT NOT NULL, input TEXT NOT NULL, rev INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS steps(flow TEXT NOT NULL REFERENCES flows(id), name TEXT NOT NULL, state TEXT NOT NULL,
  epoch INTEGER NOT NULL DEFAULT 0, token TEXT, result TEXT, expires INTEGER, PRIMARY KEY(flow,name));
CREATE TABLE IF NOT EXISTS outbox(flow TEXT NOT NULL, step TEXT NOT NULL, stable TEXT NOT NULL UNIQUE,
  payload TEXT NOT NULL, PRIMARY KEY(flow,step), FOREIGN KEY(flow,step) REFERENCES steps(flow,name));
CREATE TABLE IF NOT EXISTS receipts(flow TEXT NOT NULL REFERENCES flows(id), request TEXT NOT NULL,
  body_hash TEXT NOT NULL, response TEXT NOT NULL, PRIMARY KEY(flow,request));
CREATE TABLE IF NOT EXISTS events(flow TEXT NOT NULL REFERENCES flows(id), rev INTEGER NOT NULL,
  operation TEXT NOT NULL, occupied INTEGER NOT NULL, PRIMARY KEY(flow,rev));
"""

class Store:
    def __init__(self,path):
        self.db=sqlite3.connect(path,timeout=5,isolation_level=None)
        self.db.row_factory=sqlite3.Row
        self.db.execute("PRAGMA foreign_keys=ON")
        self.db.execute("PRAGMA busy_timeout=5000")
        self.db.execute("PRAGMA journal_mode=DELETE")
        self.db.execute("PRAGMA synchronous=FULL")
        self.db.executescript(SCHEMA)

    def close(self):
        self.db.close()

    @contextmanager
    def tx(self):
        self.db.execute("BEGIN IMMEDIATE")
        try:
            yield
            self.db.execute("COMMIT")
        except BaseException:
            self.db.execute("ROLLBACK")
            raise

    def register(self,id,steps,cap):
        check(named(id),"definition_id")
        g=graph(steps,cap);h=digest(g)
        with self.tx():
            row=self.db.execute("SELECT hash FROM defs WHERE id=?",(id,)).fetchone()
            if row:
                check(row["hash"]==h,"immutable_definition")
            else:
                self.db.execute("INSERT INTO defs VALUES(?,?,?)",(id,h,canon(g)))
        return h

    def create(self,id,definition,expected_hash,authority,input_digest):
        check(named(id) and named(definition) and all(map(hashed,(expected_hash,authority,input_digest))),"instance_shape")
        with self.tx():
            d=self.db.execute("SELECT * FROM defs WHERE id=?",(definition,)).fetchone()
            check(d and d["hash"]==expected_hash,"definition_fence")
            f=self.db.execute("SELECT * FROM flows WHERE id=?",(id,)).fetchone()
            if f:
                check((f["def_id"],f["def_hash"],f["authority"],f["input"])==(definition,expected_hash,authority,input_digest),"instance_conflict")
                return f["rev"]
            self.db.execute("INSERT INTO flows(id,def_id,def_hash,authority,input) VALUES(?,?,?,?,?)",(id,definition,expected_hash,authority,input_digest))
            self.db.executemany("INSERT INTO steps(flow,name,state) VALUES(?,?,'PENDING')",[(id,k) for k in json.loads(d["body"])["order"]])
            return 0

    def _load(self,id,authority):
        f=self.db.execute("SELECT * FROM flows WHERE id=?",(id,)).fetchone()
        check(f and hashed(authority) and f["authority"]==authority,"authority_fence")
        d=self.db.execute("SELECT * FROM defs WHERE id=?",(f["def_id"],)).fetchone()
        g=json.loads(d["body"])
        check(d["hash"]==f["def_hash"]==digest(g),"definition_fence")
        rows={r["name"]:dict(r) for r in self.db.execute("SELECT * FROM steps WHERE flow=?",(id,))}
        check(set(rows)==set(g["steps"]),"incomplete_snapshot")
        return f,g,rows

    @staticmethod
    def occupied(rows):
        return sum(r["state"] in OCCUPIED for r in rows.values())

    def state(self,id,authority):
        with self.tx():
            f,g,rows=self._load(id,authority)
            return {"rev":f["rev"],"occupied":self.occupied(rows),"states":{k:r["state"] for k,r in sorted(rows.items())}}

    def _mutate(self,id,authority,rev,req,body,fn):
        check(named(req) and boundedint(rev),"request_shape")
        body_hash=digest({"revision":rev,"body":body})
        with self.tx():
            f,g,rows=self._load(id,authority)
            old=self.db.execute("SELECT * FROM receipts WHERE flow=? AND request=?",(id,req)).fetchone()
            if old:
                check(old["body_hash"]==body_hash,"request_conflict")
                return json.loads(old["response"])
            check(f["rev"]==rev,"stale_revision")
            response=fn(f,g,rows)
            _,_,next_rows=self._load(id,authority)
            occupied=self.occupied(next_rows)
            check(occupied<=g["cap"],"capacity")
            response["rev"]=rev+1
            self.db.execute("UPDATE flows SET rev=? WHERE id=?",(rev+1,id))
            self.db.execute("INSERT INTO events VALUES(?,?,?,?)",(id,rev+1,body["op"],occupied))
            self.db.execute("INSERT INTO receipts VALUES(?,?,?,?)",(id,req,body_hash,canon(response)))
            return response

    def claim(self,id,authority,rev,req,step,now,crash=None):
        check(named(step) and boundedint(now),"claim_shape")
        def work(f,g,rows):
            check(step in rows and rows[step]["state"]=="PENDING","not_pending")
            check(self.occupied(rows)<g["cap"],"capacity")
            deps=[]
            for dep in g["steps"][step]:
                r=rows[dep]
                check(r["state"]=="SUCCEEDED","dependency_unresolved")
                check(boundedint(r["expires"]) and now<r["expires"],"dependency_expired")
                result=json.loads(r["result"])
                check(type(result) is dict and set(result)=={"schema","value"} and result["schema"]=="synthetic-i53-v1" and boundedint(result["value"],-MAX_INT),"dependency_type")
                deps.append({"step":dep,"result":result})
            stable=digest([id,f["def_hash"],step])
            token=hashlib.sha256(os.urandom(32)).hexdigest()
            epoch=rows[step]["epoch"]+1
            self.db.execute("UPDATE steps SET state='RUNNING',epoch=?,token=? WHERE flow=? AND name=?",(epoch,token,id,step))
            if crash=="before_outbox":
                os._exit(71)
            payload=canon({"definition":f["def_hash"],"input":f["input"],"dependencies":deps})
            self.db.execute("INSERT INTO outbox VALUES(?,?,?,?)",(id,step,stable,payload))
            return {"step":step,"epoch":epoch,"token":token,"stable":stable,"input":json.loads(payload)}
        result=self._mutate(id,authority,rev,req,{"op":"claim","step":step,"now":now},work)
        if crash=="after_commit":
            os._exit(72)
        return result

    def transition(self,id,authority,rev,req,step,epoch,token,kind,now,result=None,ttl=None):
        check(named(step) and boundedint(epoch,1) and hashed(token) and boundedint(now),"settle_shape")
        check(kind in ("SUCCEEDED","FAILED","UNKNOWN","CANCELLED"),"settle_kind")
        if kind=="SUCCEEDED":
            check(type(result) is dict and set(result)=={"schema","value"} and result["schema"]=="synthetic-i53-v1" and boundedint(result["value"],-MAX_INT),"result_type")
            check(boundedint(ttl,1,3600) and now<=MAX_INT-ttl,"ttl")
        else:
            check(result is None and ttl is None,"unexpected_result")
        def work(f,g,rows):
            r=rows.get(step)
            check(r and r["epoch"]==epoch and r["token"]==token,"lease_fence")
            check((kind=="CANCELLED" and r["state"]=="CANCEL_REQUESTED") or
                  (kind in ("SUCCEEDED","FAILED","UNKNOWN") and r["state"]=="RUNNING"),"state_fence")
            # UNKNOWN retains lease/capacity indefinitely. No attempt or recovery is inferred.
            self.db.execute("UPDATE steps SET state=?,token=?,result=?,expires=? WHERE flow=? AND name=?",
                (kind,token if kind=="UNKNOWN" else None,canon(result) if result is not None else None,now+ttl if ttl else None,id,step))
            return {"step":step,"state":kind}
        return self._mutate(id,authority,rev,req,{"op":"transition","step":step,"epoch":epoch,"token":token,"kind":kind,"now":now,"result":result,"ttl":ttl},work)

    def cancel(self,id,authority,rev,req):
        def work(f,g,rows):
            self.db.execute("UPDATE steps SET state='CANCELLED' WHERE flow=? AND state='PENDING'",(id,))
            self.db.execute("UPDATE steps SET state='CANCEL_REQUESTED' WHERE flow=? AND state='RUNNING'",(id,))
            # UNKNOWN is never interpreted as stopped; existing cancel request stays occupied.
            return {"cancel_requested":True}
        return self._mutate(id,authority,rev,req,{"op":"cancel"},work)
