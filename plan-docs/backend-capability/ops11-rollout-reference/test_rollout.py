import unittest,subprocess,sys,json,hashlib,struct,dataclasses,os
from rollout import *
D="a"*64; F="b"*64; E="c"*64
def ver(n,bp,epoch=E):return {"version":n,"basis_points":bp,"cohort_epoch":epoch}
def doc(g=1,h=None,p=None,mode="advance",**kw):
    return dict({"schema_version":1,"scope":SCOPE,"deployment_digest":D,"contract_fingerprint":F,"generation":g,"head":h or ver(1,0),"previous":p,"mode":mode},**kw)
def authority(raw,g=1,d=D,f=F):return Authority(d,f,g,hexdigest(raw))
def config(v): 
    raw=canonical(v);return load(raw,authority(raw,v["generation"],v["deployment_digest"],v["contract_fingerprint"]))
def key(i):return hashlib.sha256(i.to_bytes(8,"big")).digest()
class Tests(unittest.TestCase):
    def refuse(self,code,fn):
        with self.assertRaises(Refused) as e:fn()
        self.assertEqual(e.exception.code,code)
        self.assertEqual(str(e.exception),code)
    def invalid(self,d,code):
        r=canonical(d);self.refuse(code,lambda:load(r,authority(r,d.get("generation",1) if type(d.get("generation",1)) is int else 1)))
    def test_default_optin_and_boundary(self):
        for bp,v in [(0,"baseline"),(10000,"compact_diagnostics")]:
            c=config(doc(h=ver(1,bp)))
            for i in range(200): self.assertEqual(evaluate(c,key(i)),Decision(1,v))
    def test_canonical_approval_and_exact_authority(self):
        d=doc();r=canonical(d);a=authority(r)
        self.assertEqual(load(r,a).generation,1)
        self.refuse("unapproved_config",lambda:load(r+b" ",a))
        self.refuse("deployment_mismatch",lambda:load(r,authority(r,d="d"*64)))
        self.refuse("contract_mismatch",lambda:load(r,authority(r,f="e"*64)))
        self.refuse("generation_mismatch",lambda:load(r,authority(r,g=2)))
        self.refuse("authority_shape",lambda:load(r,Authority(D,F,True,hexdigest(r))))
        self.refuse("authority_shape",lambda:load(r,Authority(D,F,1,"not-digest")))
    def test_strict_structure_size_and_duplicate(self):
        for field in ("authorization","tenant","policy","feature_flags","unknown"):
            self.invalid(doc(**{field:True}),"config_shape")
        self.invalid(doc(scope="auth"),"scope_not_allowed")
        self.invalid(doc(scope="tenant_predicate"),"scope_not_allowed")
        self.invalid(doc(schema_version=True),"schema_version")
        self.invalid(doc(schema_version=2),"schema_version")
        self.invalid(doc(mode="anything"),"mode")
        self.invalid(doc(mode="rollback"),"rollback_missing_previous")
        for raw,code in [(b'{','malformed_config'),(b'\xff','malformed_config'),(b'{"scope":"one","scope":"two"}','duplicate_field'),(b'{"x":NaN}','nonfinite'),(b' '*4097,'config_size')]:
            self.refuse(code,lambda raw=raw:load(raw,authority(raw)))
    def test_version_types_and_ranges(self):
        for v,code in [(ver(True,10),"version_number"),(ver(0,10),"version_number"),(ver(2**53,10),"version_number"),(ver(1,True),"basis_points"),(ver(1,-1),"basis_points"),(ver(1,10001),"basis_points"),(ver(1,1.5),"basis_points"),(ver(1,1,"bad"),"cohort_epoch"),(dict(ver(1,1),policy=True),"version_shape")]:
            self.invalid(doc(h=v),code)
        self.invalid(doc(h=ver(1,1),p=ver(1,0)),"version_order")
        self.invalid(doc(h=ver(1,1),p=ver(2,0)),"version_order")
    def test_framing_and_independent_golden(self):
        self.assertNotEqual(frame([b"a",b"bc"]),frame([b"ab",b"c"]))
        self.assertNotEqual(frame([b"ab",b""]),frame([b"",b"ab"]))
        c=config(doc(h=ver(8,3210)));k=key(7)
        parts=[b"aip.rollout.cohort.v1",bytes.fromhex(D),bytes.fromhex(F),SCOPE.encode(),bytes.fromhex(E),k]
        ref=hashlib.sha256(b"".join(struct.pack(">I",len(p))+p for p in parts)).digest()
        expected=int.from_bytes(ref[:8],"big")*10000//2**64
        self.assertEqual(bucket(c,c.head,k),expected)
        self.assertEqual(expected,2208) # independently fixed vector below
    def test_cohort_monotonic_and_stable_property(self):
        low=config(doc(h=ver(1,1000)))
        high=config(doc(g=2,h=ver(2,6000),p=ver(1,1000)))
        validate_successor(low,high)
        l=[];h=[]
        for i in range(10000):
            k=key(i); bl=bucket(low,low.head,k);bh=bucket(high,high.head,k)
            self.assertEqual(bl,bh);self.assertTrue(0<=bl<10000)
            l.append(evaluate(low,k).variant=="compact_diagnostics")
            h.append(evaluate(high,k).variant=="compact_diagnostics")
        self.assertTrue(all(not a or b for a,b in zip(l,h)))
        self.assertTrue(800<sum(l)<1200 and 5700<sum(h)<6300)
        print("PROPERTY cohort samples=10000 low=%d high=%d"%(sum(l),sum(h)))
    def test_restart_determinism_and_no_key_leak(self):
        c=config(doc(h=ver(1,5500))); k=key(23)
        raw=canonical(doc(h=ver(1,5500)))
        # Separate interpreter, fixed source/raw/authority; compare normalized output.
        script='from rollout import *;import sys; raw=bytes.fromhex(sys.argv[1]); a=Authority("a"*64,"b"*64,1,hexdigest(raw)); c=load(raw,a); print(canonical(evaluate(c,bytes.fromhex(sys.argv[2])).__dict__).decode())'
        result=subprocess.check_output([sys.executable,"-c",script,raw.hex(),k.hex()],text=True).strip()
        self.assertEqual(json.loads(result),dataclasses.asdict(evaluate(c,k)))
        self.assertNotIn(k.hex(),result)
        p=dataclasses.asdict(pin(c,k));self.assertEqual(set(p),{"deployment_digest","contract_fingerprint","version","version_digest","variant"})
        self.assertNotIn(k.hex(),json.dumps(p))
    def test_rollback_and_pinned_job(self):
        a=config(doc(h=ver(1,0)))
        b=validate_successor(a,config(doc(g=2,h=ver(2,10000),p=ver(1,0))))
        p=pin(b,key(3));self.assertEqual(resume(b,p),Decision(2,"compact_diagnostics"))
        rollback=validate_successor(b,config(doc(g=3,h=ver(2,10000),p=ver(1,0),mode="rollback")))
        self.assertEqual(evaluate(rollback,key(3)),Decision(1,"baseline"))
        self.assertEqual(resume(rollback,p),Decision(2,"compact_diagnostics"))
        self.refuse("generation_stale",lambda:validate_successor(rollback,b))
        self.refuse("rollback_not_exact",lambda:validate_successor(b,config(doc(g=3,h=ver(2,10000),p=ver(1,5),mode="rollback"))))
        self.refuse("rollback_not_exact",lambda:validate_successor(rollback,config(doc(g=4,h=ver(2,10000),p=ver(1,0),mode="rollback"))))
        new=validate_successor(rollback,config(doc(g=4,h=ver(3,100),p=ver(1,0))))
        self.refuse("pin_version_unavailable",lambda:resume(new,p))
        self.refuse("advance_not_exact",lambda:validate_successor(b,config(doc(g=3,h=ver(2,500),p=ver(1,0)))))
        self.refuse("advance_not_exact",lambda:validate_successor(b,config(doc(g=3,h=ver(3,500),p=ver(1,0)))))
    def test_pinned_resume_in_fresh_process(self):
        old=config(doc(g=2,h=ver(2,10000),p=ver(1,0)))
        p=pin(old,key(8))
        raw=canonical(doc(g=3,h=ver(2,10000),p=ver(1,0),mode="rollback"))
        script='from rollout import *; import sys; raw=bytes.fromhex(sys.argv[1]); a=Authority("a"*64,"b"*64,3,hexdigest(raw)); c=load(raw,a); p=JobPin(**json.loads(sys.argv[2])); print(canonical(resume(c,p).__dict__).decode())'
        result=subprocess.check_output([sys.executable,"-c",script,raw.hex(),json.dumps(dataclasses.asdict(p))],text=True).strip()
        self.assertEqual(json.loads(result),{"version":2,"variant":"compact_diagnostics"})
        self.assertEqual(evaluate(load(raw,authority(raw,3)),key(8)),Decision(1,"baseline"))
    def test_pin_authority_versions_and_inputs(self):
        c=config(doc(h=ver(1,0)));p=pin(c,key(1))
        for x in (b"",b"x"*31,b"x"*33,"raw-user-id",1):
            self.refuse("invalid_cohort_key",lambda x=x:evaluate(c,x))
        self.refuse("pin_authority_mismatch",lambda:resume(c,dataclasses.replace(p,deployment_digest="d"*64)))
        self.refuse("pin_authority_mismatch",lambda:resume(c,dataclasses.replace(p,contract_fingerprint="e"*64)))
        self.refuse("pin_version_unavailable",lambda:resume(c,dataclasses.replace(p,version=2)))
        self.refuse("pin_version_unavailable",lambda:resume(c,dataclasses.replace(p,version_digest="e"*64)))
        self.refuse("pin_variant_invalid",lambda:resume(c,dataclasses.replace(p,variant="compact_diagnostics")))
        self.refuse("pin_shape",lambda:resume(c,dataclasses.replace(p,variant="allow")))
        self.refuse("pin_shape",lambda:resume(c,dataclasses.replace(p,version=True)))
        other=config(doc(g=2,h=ver(2,0),p=ver(1,0),deployment_digest="d"*64))
        self.refuse("authority_changed",lambda:validate_successor(c,other))

if __name__=="__main__":unittest.main(verbosity=2)
