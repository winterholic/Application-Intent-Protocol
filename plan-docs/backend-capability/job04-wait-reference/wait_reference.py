"""Unexposed Alternative B wait/signal evaluation. Trusted local synthetic authority and clock.
No AIP job, lease, worker, external effect, provider, production migration or API.
"""
import hashlib
import json
import os
import re
import sqlite3
from contextlib import contextmanager

MAX_INT = 2**53-1
DAY = 86400
NAME = re.compile(r"[a-zA-Z][a-zA-Z0-9_-]{0,63}\Z")
DIGEST = re.compile(r"[0-9a-f]{64}\Z")
ROLES = ("owner", "manager", "finance", "timer")
VOTERS = ("manager", "finance")

class Refused(ValueError):
    pass

def check(ok, code):
    if not ok:
        raise Refused(code)

def named(v):
    return type(v) is str and NAME.fullmatch(v) is not None

def hashed(v):
    return type(v) is str and DIGEST.fullmatch(v) is not None

def number(v, lo=0, hi=MAX_INT):
    return type(v) is int and lo <= v <= hi

def canon(v):
    return json.dumps(v, sort_keys=True, separators=(",", ":"), ensure_ascii=True, allow_nan=False)

def digest(v):
    return hashlib.sha256(canon(v).encode()).hexdigest()

SCHEMA = """
CREATE TABLE IF NOT EXISTS definitions(id TEXT PRIMARY KEY, hash TEXT NOT NULL, body TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS deployment(id TEXT PRIMARY KEY, hash TEXT NOT NULL, epoch INTEGER NOT NULL CHECK(epoch>=1));
CREATE TABLE IF NOT EXISTS actor(subject TEXT PRIMARY KEY, role TEXT NOT NULL CHECK(role IN ('owner','manager','finance','timer')), generation INTEGER NOT NULL CHECK(generation>=1), enabled INTEGER NOT NULL CHECK(enabled IN (0,1)));
CREATE TABLE IF NOT EXISTS waits(flow TEXT PRIMARY KEY, def_id TEXT NOT NULL REFERENCES definitions(id),
  def_hash TEXT NOT NULL, deployment_id TEXT NOT NULL REFERENCES deployment(id), deployment_hash TEXT NOT NULL,
  deployment_epoch INTEGER NOT NULL, input_digest TEXT NOT NULL, step TEXT NOT NULL,
  binding TEXT NOT NULL, binding_hash TEXT NOT NULL, created INTEGER NOT NULL, deadline INTEGER NOT NULL,
  last_at INTEGER NOT NULL CHECK(last_at>=created), revision INTEGER NOT NULL CHECK(revision>=0), state TEXT NOT NULL CHECK(state IN ('WAITING','APPROVED','REFUSED','EXPIRED','CANCELLED')), output TEXT, CHECK(deadline>created), CHECK((state='APPROVED')=(output IS NOT NULL)));
CREATE TABLE IF NOT EXISTS signals(signal_id TEXT PRIMARY KEY, flow TEXT NOT NULL REFERENCES waits(flow),
  step TEXT NOT NULL, subject TEXT NOT NULL, role TEXT NOT NULL CHECK(role IN ('manager','finance')), decision TEXT NOT NULL CHECK(decision IN ('APPROVE','REFUSE')),
  accepted_revision INTEGER NOT NULL, at INTEGER NOT NULL, UNIQUE(flow,role));
CREATE TABLE IF NOT EXISTS receipts(flow TEXT NOT NULL REFERENCES waits(flow), request TEXT NOT NULL,
  body_hash TEXT NOT NULL, response TEXT NOT NULL, PRIMARY KEY(flow,request));
CREATE TABLE IF NOT EXISTS events(flow TEXT NOT NULL REFERENCES waits(flow), revision INTEGER NOT NULL,
  operation TEXT NOT NULL, subject TEXT NOT NULL, state TEXT NOT NULL, at INTEGER NOT NULL,
  PRIMARY KEY(flow,revision));
"""

class Store:
    def __init__(self, path):
        self.db = sqlite3.connect(path, timeout=5, isolation_level=None)
        self.db.row_factory = sqlite3.Row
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
            if self.db.in_transaction:
                self.db.execute("ROLLBACK")
            raise

    def register(self, def_id, step, ttl):
        check(named(def_id) and named(step) and number(ttl, 1, 30*DAY), "definition_shape")
        body = {"reference":"synthetic-wait-v1", "policy":"manager-finance-all-approve",
                "step":step, "ttl":ttl, "voters":list(VOTERS)}
        h = digest(body)
        with self.tx():
            row = self.db.execute("SELECT hash,body FROM definitions WHERE id=?", (def_id,)).fetchone()
            if row:
                check(row["hash"] == h and row["body"] == canon(body), "immutable_definition")
            else:
                self.db.execute("INSERT INTO definitions VALUES(?,?,?)", (def_id,h,canon(body)))
        return h

    # Trusted synthetic fixture administration only. Never an application API/client claim.
    def set_deployment(self, dep_id, dep_hash):
        check(named(dep_id) and hashed(dep_hash), "deployment_shape")
        with self.tx():
            row = self.db.execute("SELECT * FROM deployment WHERE id=?", (dep_id,)).fetchone()
            if row:
                epoch = row["epoch"]
                if row["hash"] != dep_hash:
                    epoch += 1
                    self.db.execute("UPDATE deployment SET hash=?,epoch=? WHERE id=?", (dep_hash,epoch,dep_id))
                return epoch
            self.db.execute("INSERT INTO deployment VALUES(?,?,1)", (dep_id,dep_hash))
            return 1

    def set_actor(self, subject, role, enabled):
        check(named(subject) and type(role) is str and role in ROLES and type(enabled) is bool, "actor_shape")
        with self.tx():
            row = self.db.execute("SELECT * FROM actor WHERE subject=?", (subject,)).fetchone()
            if row:
                gen = row["generation"]
                if row["role"] != role or bool(row["enabled"]) != enabled:
                    gen += 1
                    self.db.execute("UPDATE actor SET role=?,generation=?,enabled=? WHERE subject=?", (role,gen,int(enabled),subject))
                return gen
            self.db.execute("INSERT INTO actor VALUES(?,?,1,?)", (subject,role,int(enabled)))
            return 1

    def _binding(self, bindings):
        check(type(bindings) is dict and set(bindings) == set(ROLES), "binding_shape")
        for role in ROLES:
            row = bindings[role]
            check(type(row) is dict and set(row) == {"subject","generation"} and named(row["subject"]) and number(row["generation"],1), "binding_shape")
        check(len({v["subject"] for v in bindings.values()}) == len(ROLES), "distinct_participants")
        return canon(bindings)

    def _current(self, dep_id, dep_hash, dep_epoch, bindings):
        dep = self.db.execute("SELECT * FROM deployment WHERE id=?", (dep_id,)).fetchone()
        check(dep is not None and dep["hash"] == dep_hash and dep["epoch"] == dep_epoch, "deployment_fence")
        for role, binding in bindings.items():
            actor = self.db.execute("SELECT * FROM actor WHERE subject=?", (binding["subject"],)).fetchone()
            check(actor is not None and actor["enabled"] == 1 and actor["role"] == role and actor["generation"] == binding["generation"], "authority_fence")

    def create(self, flow, def_id, def_hash, dep_id, dep_hash, dep_epoch, input_digest, bindings, owner, owner_generation, now):
        check(all(map(named,(flow,def_id,dep_id,owner))) and all(map(hashed,(def_hash,dep_hash,input_digest))) and number(dep_epoch,1) and number(owner_generation,1) and number(now), "instance_shape")
        binding_body = self._binding(bindings)
        check(bindings["owner"] == {"subject":owner,"generation":owner_generation}, "owner_fence")
        with self.tx():
            row = self.db.execute("SELECT * FROM definitions WHERE id=?", (def_id,)).fetchone()
            check(row is not None and row["hash"] == def_hash, "definition_fence")
            body = json.loads(row["body"])
            check(digest(body) == def_hash and now <= MAX_INT-body["ttl"], "definition_fence")
            self._current(dep_id,dep_hash,dep_epoch,bindings)
            old = self.db.execute("SELECT * FROM waits WHERE flow=?", (flow,)).fetchone()
            identity=(def_id,def_hash,dep_id,dep_hash,dep_epoch,input_digest,binding_body,now)
            if old:
                check((old["def_id"],old["def_hash"],old["deployment_id"],old["deployment_hash"],old["deployment_epoch"],old["input_digest"],old["binding"],old["created"])==identity, "instance_conflict")
                return self._state(old)
            self.db.execute("INSERT INTO waits VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,0,'WAITING',NULL)",
                (flow,def_id,def_hash,dep_id,dep_hash,dep_epoch,input_digest,body["step"],binding_body,digest(bindings),now,now+body["ttl"],now))
            return self._state(self.db.execute("SELECT * FROM waits WHERE flow=?", (flow,)).fetchone())

    @staticmethod
    def _context(flow,context):
        check(named(flow) and type(context) is dict and set(context)=={"definition","deployment","epoch","input","subject","generation"}, "context_shape")
        check(all(map(hashed,(context["definition"],context["deployment"],context["input"]))) and named(context["subject"]) and number(context["epoch"],1) and number(context["generation"],1), "context_shape")
    def _load(self, flow, context):
        self._context(flow,context)
        row = self.db.execute("SELECT * FROM waits WHERE flow=?", (flow,)).fetchone()
        check(row is not None, "authority_fence")
        check(row["def_hash"]==context["definition"] and row["input_digest"]==context["input"], "definition_or_input_fence")
        check(row["deployment_hash"]==context["deployment"] and row["deployment_epoch"]==context["epoch"], "deployment_fence")
        definition=self.db.execute("SELECT * FROM definitions WHERE id=?", (row["def_id"],)).fetchone()
        check(definition is not None and definition["hash"]==row["def_hash"] and digest(json.loads(definition["body"]))==row["def_hash"], "definition_fence")
        body=json.loads(definition["body"])
        check(row["step"]==body["step"] and row["deadline"]==row["created"]+body["ttl"],"definition_fence")
        bindings=json.loads(row["binding"])
        check(self._binding(bindings)==row["binding"] and digest(bindings)==row["binding_hash"], "binding_fence")
        # Conservative model: even a previous voter's revoked/changed grant stops all
        # further operations; no automatic rebinding or quorum inferred from stale votes.
        self._current(row["deployment_id"],row["deployment_hash"],row["deployment_epoch"],bindings)
        role=next((r for r,b in bindings.items() if b=={"subject":context["subject"],"generation":context["generation"]}),None)
        check(role is not None, "authority_fence")
        return row,role

    def _state(self, row):
        return {"flow":row["flow"],"step":row["step"],"revision":row["revision"],"state":row["state"],
                "deadline":row["deadline"],"output":json.loads(row["output"]) if row["output"] is not None else None}

    def state(self, flow, context):
        with self.tx():
            row,_=self._load(flow,context)
            return self._state(row)

    def _mutate(self, flow, step, context, revision, request, now, operation, parameters, work, crash=None):
        check(named(step) and named(request) and number(revision) and number(now), "request_shape")
        check(crash in (None,"before_commit","after_commit"), "test_fault_shape")
        self._context(flow,context)
        request_hash=digest({"flow":flow,"step":step,"context":context,"expected_revision":revision,"now":now,"operation":operation,"parameters":parameters})
        with self.tx():
            row,role=self._load(flow,context)
            check(row["step"]==step,"step_fence")
            old=self.db.execute("SELECT * FROM receipts WHERE flow=? AND request=?",(flow,request)).fetchone()
            if old:
                check(old["body_hash"]==request_hash,"request_conflict")
                return json.loads(old["response"]) # historical receipt, not current state
            check(row["revision"]==revision,"stale_revision")
            check(row["state"]=="WAITING","terminal_wait")
            check(now>=row["last_at"],"clock_regression")
            state,output=work(row,role)
            next_revision=revision+1
            self.db.execute("UPDATE waits SET revision=?,last_at=?,state=?,output=? WHERE flow=? AND revision=?",
                (next_revision,now,state,canon(output) if output is not None else None,flow,revision))
            result={"flow":flow,"step":step,"revision":next_revision,"state":state,"output":output}
            self.db.execute("INSERT INTO events VALUES(?,?,?,?,?,?)",(flow,next_revision,operation,context["subject"],state,now))
            self.db.execute("INSERT INTO receipts VALUES(?,?,?,?)",(flow,request,request_hash,canon(result)))
            if crash=="before_commit":
                os._exit(71)
        if crash=="after_commit":
            os._exit(72)
        return result

    def signal(self, flow, step, context, revision, request, signal_id, decision, now, crash=None):
        check(named(signal_id) and type(decision) is str and decision in ("APPROVE","REFUSE"), "signal_shape")
        def work(row,role):
            check(role in VOTERS,"signal_authority")
            check(now<row["deadline"],"deadline_reached")
            check(self.db.execute("SELECT 1 FROM signals WHERE signal_id=?",(signal_id,)).fetchone() is None,"signal_used")
            check(self.db.execute("SELECT 1 FROM signals WHERE flow=? AND role=?",(flow,role)).fetchone() is None,"voter_used")
            self.db.execute("INSERT INTO signals VALUES(?,?,?,?,?,?,?,?)",
                (signal_id,flow,step,context["subject"],role,decision,revision+1,now))
            if decision=="REFUSE":
                return "REFUSED",None
            votes={r["role"]:r["decision"] for r in self.db.execute("SELECT role,decision FROM signals WHERE flow=?",(flow,))}
            if all(votes.get(r)=="APPROVE" for r in VOTERS):
                return "APPROVED",{"schema":"synthetic-approval-v1","approved":True,"quorum":list(VOTERS),"inputDigest":row["input_digest"]}
            return "WAITING",None
        return self._mutate(flow,step,context,revision,request,now,"signal",{"signal_id":signal_id,"decision":decision},work,crash)

    def cancel(self, flow, step, context, revision, request, now):
        def work(row,role):
            check(role=="owner","cancel_authority")
            check(now<row["deadline"],"deadline_reached")
            return "CANCELLED",None
        return self._mutate(flow,step,context,revision,request,now,"cancel",{},work)

    def expire(self, flow, step, context, revision, request, now):
        def work(row,role):
            check(role=="timer","expire_authority")
            check(now>=row["deadline"],"not_due")
            return "EXPIRED",None
        return self._mutate(flow,step,context,revision,request,now,"expire",{},work)
