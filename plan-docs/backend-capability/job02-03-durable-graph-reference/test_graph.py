import json
import os
import sqlite3
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path
from graph import Store, Refused, digest, graph

AUTH=digest("fixture authority");OTHER=digest("other")
D=digest("fixture input")
STEPS={"join":["right","left"],"right":[],"left":[],"separate":[]}
def val(x):return {"schema":"synthetic-i53-v1","value":x}

class TestGraph(unittest.TestCase):
    def setUp(self):
        self.tmp=tempfile.TemporaryDirectory()
        self.path=str(Path(self.tmp.name)/"graph.db")
        self.s=Store(self.path)
        self.h=self.s.register("def",STEPS,2)
        self.s.create("flow","def",self.h,AUTH,D)
    def tearDown(self):
        self.s.close()
        self.tmp.cleanup()
    def snapshot(self):
        db=sqlite3.connect(f"file:{self.path}?mode=ro",uri=True)
        try:
            return tuple((t,tuple(db.execute(f"SELECT * FROM {t} ORDER BY 1,2"))) for t in ("defs","flows","steps","outbox","receipts","events"))
        finally:db.close()
    def refuse(self,code,fn):
        before=self.snapshot()
        with self.assertRaisesRegex(Refused, "^"+code+"$"):fn()
        self.assertEqual(before,self.snapshot())
    def claim(self,k,req,now=1):
        return self.s.claim("flow",AUTH,self.s.state("flow",AUTH)["rev"],req,k,now)
    def complete(self,c,req,n=7,now=2,ttl=10):
        return self.s.transition("flow",AUTH,self.s.state("flow",AUTH)["rev"],req,c["step"],c["epoch"],c["token"],"SUCCEEDED",now,val(n),ttl)
    def worker(self,args,gate=None):
        return subprocess.Popen([sys.executable,__file__,"worker",self.path,json.dumps(args),gate or "-"],
                                stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True)
    def release(self,gate,*processes):
        end=time.monotonic()+5
        while not all(Path(gate+"."+str(p.pid)).exists() for p in processes):
            self.assertLess(time.monotonic(),end,"worker barrier timeout")
            time.sleep(.005)
        Path(gate).touch()
    def result(self,p,expected=0):
        out,err=p.communicate(timeout=8)
        self.assertEqual(p.returncode,expected,(out,err))
        return json.loads(out) if out else None
    def test_immutable_definition_and_identity(self):
        self.assertEqual(self.s.register("def",dict(reversed(list(STEPS.items()))),2),self.h)
        self.refuse("immutable_definition",lambda:self.s.register("def",STEPS,3))
        self.refuse("instance_conflict",lambda:self.s.create("flow","def",self.h,AUTH,OTHER))
        self.refuse("definition_fence",lambda:self.s.create("bad","def",OTHER,AUTH,D))
        self.refuse("authority_fence",lambda:self.s.state("flow",OTHER))
        for steps,cap in [({"a":["a"]},1),({"a":["b"]},1),({"a":[]},17),({"a":[],"b":["a","a"]},1),({str(i):[] for i in range(65)},1)]:
            with self.assertRaises(Refused):graph(steps,cap)
    def test_two_process_cas_and_global_instance_capacity(self):
        gate=str(Path(self.tmp.name)/"go")
        a=self.worker([0,"rleft","left",1,None],gate);b=self.worker([0,"rright","right",1,None],gate)
        self.release(gate,a,b)
        results=[self.result(a),self.result(b)]
        ok=[x for x in results if x.get("ok")];bad=[x for x in results if not x.get("ok")]
        self.assertEqual(len(ok),1);self.assertEqual(bad,[{"error":"stale_revision"}])
        claimed=ok[0]["ok"]["step"];other="right" if claimed=="left" else "left"
        c=self.claim(other,"retry")
        self.assertEqual(c["rev"],2)
        self.refuse("capacity",lambda:self.claim("separate","third"))
        self.assertEqual(self.s.state("flow",AUTH)["occupied"],2)
        self.assertEqual(len(dict(self.snapshot())["outbox"]),2)
    def test_crash_before_outbox_rolls_back_after_commit_replays(self):
        before=self.snapshot()
        self.result(self.worker([0,"crash","left",1,"before_outbox"]),71)
        self.assertEqual(self.snapshot(),before)
        self.result(self.worker([0,"committed","left",1,"after_commit"]),72)
        snap=self.snapshot()
        c=self.result(self.worker([0,"committed","left",1,None]))["ok"]
        self.assertEqual(c["rev"],1);self.assertEqual(self.snapshot(),snap)
        self.refuse("request_conflict",lambda:self.s.claim("flow",AUTH,0,"committed","right",1))
        self.refuse("not_pending",lambda:self.claim("left","new"))
    def test_unknown_keeps_slot_and_cancellation_not_settlement(self):
        a=self.claim("left","a");b=self.claim("right","b")
        self.s.transition("flow",AUTH,2,"unknown",a["step"],a["epoch"],a["token"],"UNKNOWN",2)
        self.refuse("capacity",lambda:self.claim("separate","late",1000000))
        self.s.cancel("flow",AUTH,3,"cancel")
        self.assertEqual(self.s.state("flow",AUTH),{"rev":4,"occupied":2,"states":{"join":"CANCELLED","left":"UNKNOWN","right":"CANCEL_REQUESTED","separate":"CANCELLED"}})
        self.refuse("state_fence",lambda:self.s.transition("flow",AUTH,4,"unknown-stop","left",a["epoch"],a["token"],"CANCELLED",3))
        self.refuse("lease_fence",lambda:self.s.transition("flow",AUTH,4,"false-stop","right",b["epoch"]+1,b["token"],"CANCELLED",3))
        self.s.transition("flow",AUTH,4,"synthetic-stop","right",b["epoch"],b["token"],"CANCELLED",3)
        self.assertEqual(self.s.state("flow",AUTH)["occupied"],1)
    def test_typed_replay_result_expiry_and_revision(self):
        a=self.claim("left","a");rev=1
        for bad in ({"schema":"synthetic-i53-v1","value":True},{"schema":"wrong","value":2},{"schema":"synthetic-i53-v1","value":None},{"schema":"synthetic-i53-v1","value":2,"extra":1}, {"schema":"synthetic-i53-v1","value":2**53}):
            self.refuse("result_type",lambda:self.s.transition("flow",AUTH,rev,"bad","left",a["epoch"],a["token"],"SUCCEEDED",2,bad,2))
        self.refuse("lease_fence",lambda:self.s.transition("flow",AUTH,rev,"bad-fence","left",a["epoch"],OTHER,"SUCCEEDED",2,val(3),2))
        self.refuse("stale_revision",lambda:self.s.transition("flow",AUTH,0,"bad-rev","left",a["epoch"],a["token"],"SUCCEEDED",2,val(3),2))
        old=self.complete(a,"end",3,2,2);snap=self.snapshot()
        self.assertEqual(self.s.transition("flow",AUTH,rev,"end","left",a["epoch"],a["token"],"SUCCEEDED",2,val(3),2),old)
        self.assertEqual(self.snapshot(),snap)
        self.refuse("request_conflict",lambda:self.s.transition("flow",AUTH,rev,"end","left",a["epoch"],a["token"],"SUCCEEDED",2,val(3),3))
        b=self.claim("right","b");self.complete(b,"end-b",5)
        self.refuse("dependency_expired",lambda:self.claim("join","expired",4))
    def test_deterministic_fanin_restart_and_exact_sql(self):
        a=self.claim("left","a");b=self.claim("right","b")
        self.complete(b,"end-b",22)
        self.refuse("dependency_unresolved",lambda:self.claim("join","early"))
        self.complete(a,"end-a",11)
        self.s.close();self.s=Store(self.path)
        c=self.result(self.worker([4,"join","join",3,None]))["ok"]
        self.assertEqual(c["input"]["dependencies"],[{"step":"left","result":val(11)},{"step":"right","result":val(22)}])
        self.complete(c,"end-join",33)
        snap=dict(self.snapshot())
        self.assertEqual([r[1] for r in snap["events"]],list(range(1,7)))
        self.assertTrue(all(r[3]<=2 for r in snap["events"]))
        self.assertEqual(len(snap["outbox"]),3);self.assertEqual(len(set(r[2] for r in snap["outbox"])),3)
        self.assertEqual(len(snap["receipts"]),6)
        for r in snap["steps"]:
            if r[1]!="separate":
                self.assertEqual(r[2],"SUCCEEDED");self.assertIsNone(r[4])
        self.assertEqual(self.s.state("flow",AUTH)["occupied"],0)
    def test_failed_blocks_join_but_independent_branch_proceeds(self):
        a=self.claim("left","a");b=self.claim("right","b")
        self.s.transition("flow",AUTH,2,"failed","left",a["epoch"],a["token"],"FAILED",2)
        self.complete(b,"b-end")
        self.refuse("dependency_unresolved",lambda:self.claim("join","blocked"))
        c=self.claim("separate","other")
        self.assertEqual(c["step"],"separate")
    def test_two_process_cancel_completion_race(self):
        a=self.claim("left","a")
        gate=str(Path(self.tmp.name)/"race")
        p=self.worker({"op":"cancel","args":[1,"cancel"]},gate)
        q=self.worker({"op":"transition","args":[1,"complete","left",a["epoch"],a["token"],"SUCCEEDED",2,val(4),10]},gate)
        self.release(gate,p,q)
        results=[self.result(p),self.result(q)]
        self.assertEqual(sum("ok" in x for x in results),1)
        self.assertEqual([x for x in results if "error" in x],[{"error":"stale_revision"}])
        current=self.s.state("flow",AUTH)
        self.assertEqual(current["rev"],2)
        if "ok" in results[0]:
            self.assertEqual(current["states"]["left"],"CANCEL_REQUESTED")
            self.assertEqual(current["occupied"],1)
        else:
            self.assertEqual(current["states"]["left"],"SUCCEEDED")
            self.assertEqual(current["occupied"],0)
            self.assertEqual(current["states"]["join"],"PENDING")
    def test_cancel_completion_serialized_fence(self):
        a=self.claim("left","a")
        self.s.cancel("flow",AUTH,1,"stop")
        self.refuse("stale_revision",lambda:self.s.transition("flow",AUTH,1,"late","left",a["epoch"],a["token"],"SUCCEEDED",2,val(1),5))
        self.refuse("state_fence",lambda:self.s.transition("flow",AUTH,2,"later","left",a["epoch"],a["token"],"SUCCEEDED",2,val(1),5))
        self.s.transition("flow",AUTH,2,"ack","left",a["epoch"],a["token"],"CANCELLED",2)
        self.assertEqual(self.s.state("flow",AUTH)["occupied"],0)

if __name__=="__main__":
    if len(sys.argv)>1 and sys.argv[1]=="worker":
        _,_,path,args,gate=sys.argv
        if gate!="-":
            Path(gate+"."+str(os.getpid())).touch()
            end=time.monotonic()+5
            while not Path(gate).exists() and time.monotonic()<end:time.sleep(.005)
            if not Path(gate).exists():sys.exit(73)
        store=Store(path)
        try:
            payload=json.loads(args)
            if isinstance(payload,dict):
                fn={"cancel":store.cancel,"transition":store.transition}[payload["op"]];values=payload["args"]
            else:
                fn=store.claim;values=payload
            print(json.dumps({"ok":fn("flow",AUTH,*values)}),flush=True)
        except Refused as e:
            print(json.dumps({"error":str(e)}),flush=True)
        finally:store.close()
    else:
        unittest.main()
