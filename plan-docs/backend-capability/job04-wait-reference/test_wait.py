import json
import multiprocessing as mp
import os
import sqlite3
import tempfile
import unittest
from pathlib import Path
from wait_reference import Store, Refused, digest, DAY

def worker(path,method,args,barrier=None,q=None):
    st=Store(path)
    try:
        if barrier is not None: barrier.wait(10)
        try:
            result=getattr(st,method)(*args)
            if q is not None:q.put(("ok",result))
        except Refused as e:
            if q is not None:q.put(("refused",str(e)))
    finally:st.close()

class WaitSignal(unittest.TestCase):
    def setUp(self):
        self.temp=tempfile.TemporaryDirectory()
        self.path=str(Path(self.temp.name)/"wait.db")
        self.s=Store(self.path)
        self.defhash=self.s.register("purchase","approval",5*DAY)
        self.dephash=digest("deployment-A")
        self.epoch=self.s.set_deployment("deployment",self.dephash)
        self.bindings={}
        for role,name in [("owner","creator"),("manager","manager-A"),("finance","finance-B"),("timer","timer-A")]:
            self.bindings[role]={"subject":name,"generation":self.s.set_actor(name,role,True)}
        self.input=digest({"purchase":"synthetic-no-real-payment","amountMinor":100})
        self.ctx={role:{"definition":self.defhash,"deployment":self.dephash,"epoch":self.epoch,"input":self.input,**binding} for role,binding in self.bindings.items()}
        self.created=100*DAY
        self.mk("flow")
    def tearDown(self):
        self.s.close();self.temp.cleanup()
    def mk(self,flow,bindings=None):
        return self.s.create(flow,"purchase",self.defhash,"deployment",self.dephash,self.epoch,self.input,bindings or self.bindings,"creator",self.bindings["owner"]["generation"],self.created)
    def state(self,flow="flow"):
        return self.s.state(flow,self.ctx["owner"])
    def sigargs(self,role,rev,req,signal,decision="APPROVE",at=None,flow="flow",crash=None):
        return (flow,"approval",self.ctx[role],rev,req,signal,decision,self.created+DAY if at is None else at,crash)
    def signal(self,*args,**kwargs):
        return self.s.signal(*self.sigargs(*args,**kwargs))
    def rejected(self,code,fn,*args,**kwargs):
        with self.assertRaisesRegex(Refused,"^"+code+"$"):
            fn(*args,**kwargs)
    def dbrows(self,table):
        with sqlite3.connect(self.path) as db:return db.execute("SELECT * FROM "+table+" ORDER BY 1,2").fetchall()
    def snapshot(self):
        return {t:self.dbrows(t) for t in ("waits","signals","receipts","events")}
    def process(self,method,args,exitcode=0):
        ctx=mp.get_context("spawn");q=ctx.Queue()
        p=ctx.Process(target=worker,args=(self.path,method,args,None,q));p.start();p.join(20)
        if p.is_alive():p.kill();p.join();self.fail("worker timeout")
        self.assertEqual(p.exitcode,exitcode)
        if exitcode==0:
            data=q.get(timeout=5)
        else:data=None
        q.close();q.join_thread();return data
    def race(self,pairs):
        ctx=mp.get_context("spawn");b=ctx.Barrier(len(pairs));q=ctx.Queue()
        ps=[ctx.Process(target=worker,args=(self.path,m,a,b,q)) for m,a in pairs]
        for p in ps:p.start()
        for p in ps:
            p.join(20)
            if p.is_alive():p.kill();p.join();self.fail("race timeout")
            self.assertEqual(p.exitcode,0)
        out=[q.get(timeout=5) for _ in ps];q.close();q.join_thread();return out
    def assert_race_one(self,out,winner_states,refusals):
        good=[x[1] for x in out if x[0]=="ok"];bad=[x[1] for x in out if x[0]=="refused"]
        self.assertEqual(len(good),1);self.assertEqual(len(bad),1);self.assertIn(good[0]["state"],winner_states);self.assertIn(bad[0],refusals)
        return good[0]
    def test_multiday_process_restart_quorum_and_historical_receipt(self):
        self.assertEqual(self.state()["state"],"WAITING");self.assertIsNone(self.state()["output"])
        args=self.sigargs("manager",0,"req-m","signal-m",at=self.created+DAY)
        self.s.close()
        status,first=self.process("signal",args);self.assertEqual(status,"ok");self.assertEqual(first["state"],"WAITING");self.assertIsNone(first["output"])
        status,last=self.process("signal",self.sigargs("finance",1,"req-f","signal-f",at=self.created+4*DAY))
        self.assertEqual(status,"ok");self.assertEqual(last["state"],"APPROVED")
        self.assertEqual(last["output"],{"schema":"synthetic-approval-v1","approved":True,"quorum":["manager","finance"],"inputDigest":self.input})
        self.s=Store(self.path);self.assertEqual(self.state()["state"],"APPROVED")
        self.assertEqual(self.s.signal(*args),first) # replay old immutable receipt, not current state
        self.assertEqual(self.state()["revision"],2)
        self.assertEqual(self.s.set_deployment("deployment",self.dephash),self.epoch)
        self.assertEqual(self.state()["state"],"APPROVED")
        self.assertEqual(len(self.dbrows("signals")),2);self.assertEqual(len(self.dbrows("events")),2);self.assertEqual(len(self.dbrows("receipts")),2)

    def test_binding_input_step_revision_and_one_use_signal_refused_without_mutation(self):
        bad={k:dict(v) for k,v in self.bindings.items()};bad["finance"]=bad["manager"]
        self.rejected("distinct_participants",self.mk,"bad",bad)
        self.rejected("immutable_definition",self.s.register,"purchase","approval",6*DAY)
        self.rejected("signal_authority",self.signal,"owner",0,"req-o","s-o")
        self.rejected("signal_authority",self.signal,"timer",0,"req-t","s-t")
        self.rejected("stale_revision",self.signal,"manager",1,"req-stale","s-stale")
        self.rejected("request_shape",self.signal,"manager",True,"bool-rev","bool-rev")
        self.rejected("context_shape",self.s.signal,"flow","approval",{"definition":object()},0,"bad-context","bad-context","APPROVE",self.created+DAY)
        x=dict(self.ctx["manager"],input=digest("different-input"))
        self.rejected("definition_or_input_fence",self.s.signal,"flow","approval",x,0,"wrong-input","wrong-input","APPROVE",self.created+DAY)
        x=dict(self.ctx["manager"],generation=999)
        self.rejected("authority_fence",self.s.signal,"flow","approval",x,0,"wrong-gen","wrong-gen","APPROVE",self.created+DAY)
        self.rejected("step_fence",self.s.signal,"flow","other-step",self.ctx["manager"],0,"wrong-step","wrong-step","APPROVE",self.created+DAY)
        self.rejected("signal_shape",self.signal,"manager",0,"wrong-decision","sig-wrong","YES")
        self.assertEqual(self.state()["revision"],0);self.assertFalse(self.dbrows("signals"))
        first=self.signal("manager",0,"req-m","s-m");self.assertEqual(first["state"],"WAITING")
        snapshot=self.snapshot()
        self.rejected("request_conflict",self.signal,"manager",0,"req-m","s-m","REFUSE")
        self.rejected("signal_used",self.signal,"manager",1,"req-new","s-m")
        self.rejected("voter_used",self.signal,"manager",1,"req-new","s-new")
        self.rejected("clock_regression",self.signal,"finance",1,"req-back","s-back",at=self.created)
        self.assertEqual(self.snapshot(),snapshot)
        self.mk("second");snapshot=self.snapshot()
        self.rejected("signal_used",self.signal,"manager",0,"req-cross","s-m",flow="second")
        self.assertEqual(self.snapshot(),snapshot)

    def test_authority_revocation_and_deployment_fence(self):
        self.signal("manager",0,"req-m","sig-m")
        old=self.snapshot()
        self.assertEqual(self.s.set_actor("manager-A","manager",False),2)
        self.rejected("authority_fence",self.signal,"finance",1,"req-f","sig-f")
        # Historical exact retry still requires current authority.
        self.rejected("authority_fence",self.signal,"manager",0,"req-m","sig-m")
        self.assertEqual(self.s.set_actor("manager-A","manager",True),3)
        self.rejected("authority_fence",self.signal,"finance",1,"req-f","sig-f")
        self.assertEqual(self.snapshot(),old)
        # Distinct fresh instance under new actor generation can wait; old deployment cannot silently migrate.
        self.bindings["manager"]["generation"]=3;self.ctx["manager"]["generation"]=3
        self.mk("deployflow");snap=self.snapshot()
        self.assertEqual(self.s.set_deployment("deployment",digest("deployment-B")),2)
        self.rejected("deployment_fence",self.signal,"manager",0,"deploy-signal","deploy-signal",flow="deployflow")
        self.assertEqual(self.s.set_deployment("deployment",self.dephash),3)
        self.rejected("deployment_fence",self.signal,"manager",0,"deploy-signal","deploy-signal",flow="deployflow")
        self.assertEqual(self.snapshot(),snap)

    def test_expiry_and_refusal_do_not_produce_approval_or_payment(self):
        boundary=self.created+5*DAY
        self.rejected("not_due",self.s.expire,"flow","approval",self.ctx["timer"],0,"early",boundary-1)
        self.rejected("deadline_reached",self.signal,"manager",0,"late","s-late",at=boundary)
        self.rejected("deadline_reached",self.s.cancel,"flow","approval",self.ctx["owner"],0,"cancel-at-deadline",boundary)
        self.rejected("expire_authority",self.s.expire,"flow","approval",self.ctx["owner"],0,"expire-owner",boundary)
        state=self.s.expire("flow","approval",self.ctx["timer"],0,"expire",boundary)
        self.assertEqual(state["state"],"EXPIRED");self.assertIsNone(state["output"])
        self.assertEqual(len(self.dbrows("signals")),0)
        self.mk("refused")
        refused=self.signal("finance",0,"refuse","sig-refuse","REFUSE",flow="refused")
        self.assertEqual(refused["state"],"REFUSED");self.assertIsNone(refused["output"])
        self.rejected("terminal_wait",self.signal,"manager",1,"late-approve","sig-late-approve",flow="refused")

    def test_crash_before_commit_and_after_commit_no_ack_exact_replay(self):
        baseline=self.snapshot()
        self.process("signal",self.sigargs("manager",0,"req-before","signal-before",crash="before_commit"),71)
        self.assertEqual(self.snapshot(),baseline)
        ok=self.process("signal",self.sigargs("manager",0,"req-before","signal-before"))
        self.assertEqual(ok[0],"ok");self.assertEqual(ok[1]["state"],"WAITING")
        self.process("signal",self.sigargs("finance",1,"req-after","signal-after",at=self.created+2*DAY,crash="after_commit"),72)
        # Caller received no acknowledgement from exited process; persisted receipt is authoritative, no guessed outcome.
        committed=self.snapshot();result=self.process("signal",self.sigargs("finance",1,"req-after","signal-after",at=self.created+2*DAY))
        self.assertEqual(result[0],"ok");self.assertEqual(result[1]["state"],"APPROVED")
        self.assertEqual(self.snapshot(),committed);self.assertEqual(len(self.dbrows("signals")),2)
        self.assertEqual(len(self.dbrows("receipts")),2);self.assertEqual(len(self.dbrows("events")),2)

    def test_concurrent_distinct_votes_stale_revision_then_explicit_retry(self):
        out=self.race([("signal",self.sigargs("manager",0,"req-m","sig-m")),("signal",self.sigargs("finance",0,"req-f","sig-f"))])
        first=self.assert_race_one(out,{"WAITING"},{"stale_revision"})
        role=self.dbrows("signals")[0][4]
        missing="finance" if role=="manager" else "manager"
        last=self.signal(missing,1,"retry-"+missing,"sig-retry-"+missing)
        self.assertEqual(last["state"],"APPROVED");self.assertEqual(last["output"]["quorum"],["manager","finance"])
        self.assertEqual(len(self.dbrows("signals")),2);self.assertEqual(len(self.dbrows("receipts")),2)

    def test_cancel_vs_signal_transaction_winner(self):
        self.signal("manager",0,"req-m","sig-m")
        at=self.created+2*DAY
        out=self.race([("signal",self.sigargs("finance",1,"req-f","sig-f",at=at)),("cancel",("flow","approval",self.ctx["owner"],1,"cancel",at))])
        winner=self.assert_race_one(out,{"APPROVED","CANCELLED"},{"stale_revision"})
        self.assertEqual(self.state(),{**winner,"deadline":self.created+5*DAY})
        if winner["state"]=="CANCELLED":self.assertIsNone(winner["output"]);self.assertEqual(len(self.dbrows("signals")),1)
        else:self.assertEqual(len(self.dbrows("signals")),2)
        self.assertEqual(len(self.dbrows("events")),2);self.assertEqual(len(self.dbrows("receipts")),2)

    def test_expire_vs_cancel_at_exclusive_deadline(self):
        boundary=self.created+5*DAY
        out=self.race([("expire",("flow","approval",self.ctx["timer"],0,"expire",boundary)),("cancel",("flow","approval",self.ctx["owner"],0,"cancel",boundary))])
        winner=self.assert_race_one(out,{"EXPIRED"},{"stale_revision","deadline_reached"})
        self.assertIsNone(winner["output"]);self.assertEqual(self.state()["state"],"EXPIRED")
        self.assertEqual(len(self.dbrows("signals")),0);self.assertEqual(len(self.dbrows("events")),1);self.assertEqual(len(self.dbrows("receipts")),1)

    def test_expiry_vs_cancel_and_finance_signal_at_exact_deadline(self):
        self.signal("manager",0,"req-m","sig-m")
        boundary=self.created+5*DAY
        out=self.race([("expire",("flow","approval",self.ctx["timer"],1,"expire",boundary)),("cancel",("flow","approval",self.ctx["owner"],1,"cancel",boundary)),("signal",self.sigargs("finance",1,"req-f","sig-f",at=boundary))])
        good=[v for k,v in out if k=="ok"];bad=[v for k,v in out if k=="refused"]
        self.assertEqual(len(good),1);self.assertEqual(good[0]["state"],"EXPIRED");self.assertIsNone(good[0]["output"])
        self.assertEqual(len(bad),2);self.assertTrue(all(v in {"stale_revision","deadline_reached"} for v in bad))
        self.assertEqual(self.state()["state"],"EXPIRED");self.assertEqual(len(self.dbrows("signals")),1)
        self.assertEqual(len(self.dbrows("events")),2);self.assertEqual(len(self.dbrows("receipts")),2)

    def test_concurrent_exact_signal_replay_same_receipt_once(self):
        args=self.sigargs("manager",0,"req-m","sig-m")
        out=self.race([("signal",args),("signal",args)])
        self.assertEqual([k for k,_ in out],["ok","ok"])
        self.assertEqual(out[0][1],out[1][1]);self.assertEqual(self.state()["revision"],1)
        self.assertEqual(len(self.dbrows("signals")),1);self.assertEqual(len(self.dbrows("events")),1);self.assertEqual(len(self.dbrows("receipts")),1)

    def test_independent_sql_oracle_no_worker_lease_effect_and_exact_states(self):
        self.signal("manager",0,"req-m","sig-m")
        self.signal("finance",1,"req-f","sig-f",at=self.created+2*DAY)
        self.mk("cancelled");self.s.cancel("cancelled","approval",self.ctx["owner"],0,"cancel",self.created+DAY)
        self.mk("expired");self.s.expire("expired","approval",self.ctx["timer"],0,"expire",self.created+5*DAY)
        self.mk("waiting")
        with sqlite3.connect(self.path) as db:
            tables={r[0] for r in db.execute("SELECT name FROM sqlite_master WHERE type='table'")}
            self.assertEqual(tables,{"definitions","deployment","actor","waits","signals","receipts","events"})
            rows=db.execute("SELECT flow,state,revision,output FROM waits ORDER BY flow").fetchall()
            self.assertEqual([(a,b,c,d is not None) for a,b,c,d in rows],[("cancelled","CANCELLED",1,False),("expired","EXPIRED",1,False),("flow","APPROVED",2,True),("waiting","WAITING",0,False)])
            signals=db.execute("SELECT flow,role,subject,decision,accepted_revision FROM signals ORDER BY accepted_revision").fetchall()
            self.assertEqual(signals,[("flow","manager","manager-A","APPROVE",1),("flow","finance","finance-B","APPROVE",2)])
            self.assertEqual(db.execute("SELECT count(*) FROM events").fetchone()[0],4)
            self.assertEqual(db.execute("SELECT count(*) FROM receipts").fetchone()[0],4)
            self.assertEqual(db.execute("PRAGMA integrity_check").fetchone()[0],"ok")
            self.assertEqual(db.execute("PRAGMA foreign_key_check").fetchall(),[])

if __name__=="__main__": unittest.main(verbosity=2)
