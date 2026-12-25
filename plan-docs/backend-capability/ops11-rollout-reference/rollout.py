"""UNEXPOSED OPS11 reference. No service imports, config registration, feature gate or auth.
Trusted authority is supplied by an independently approved immutable deployment manifest.
Only an opt-in cosmetic diagnostic label is eligible; never feed output into policy/schema.
"""
from dataclasses import dataclass
import hashlib,json,re
from typing import Tuple

SCOPE="diagnostic_presentation"
HEX=re.compile(r"[0-9a-f]{64}\Z")
MAX_GENERATION=2**53-1
MAX_BYTES=4096
class Refused(ValueError):
    def __init__(self,code): self.code=code;super().__init__(code)
def require(test,code):
    if not test:raise Refused(code)
def hexdigest(v): return hashlib.sha256(v).hexdigest()
def ishex(v):return type(v) is str and bool(HEX.fullmatch(v))
def integer(v,lo,hi):return type(v) is int and lo<=v<=hi
def keys(o,n):return type(o) is dict and set(o)==set(n)
def strict_pairs(pairs):
    d={}
    for k,v in pairs:
        require(k not in d,"duplicate_field")
        d[k]=v
    return d
def invalid_constant(_): raise Refused("nonfinite")
def canonical(obj):
    return json.dumps(obj,sort_keys=True,separators=(",",":"),ensure_ascii=True,allow_nan=False).encode()
@dataclass(frozen=True)
class Authority:
    deployment_digest:str
    contract_fingerprint:str
    generation:int
    config_sha256:str
    # Authority is trusted immutable metadata, NOT caller JSON.
@dataclass(frozen=True)
class Version:
    version:int
    cohort_epoch:str
    basis_points:int
    def digest(self):
        return hexdigest(canonical({"version":self.version,"cohort_epoch":self.cohort_epoch,"basis_points":self.basis_points}))
@dataclass(frozen=True)
class Config:
    deployment_digest:str
    contract_fingerprint:str
    generation:int
    head:Version
    previous:Version|None
    mode:str
    def selected(self): return self.head if self.mode=="advance" else self.previous
@dataclass(frozen=True)
class Decision:
    version:int
    variant:str
@dataclass(frozen=True)
class JobPin:
    # Trusted accepted-job metadata only. No actor/tenant key is persisted by this reference.
    deployment_digest:str
    contract_fingerprint:str
    version:int
    version_digest:str
    variant:str

def version(v):
    require(keys(v,("version","cohort_epoch","basis_points")),"version_shape")
    require(integer(v["version"],1,MAX_GENERATION),"version_number")
    require(ishex(v["cohort_epoch"]),"cohort_epoch")
    require(integer(v["basis_points"],0,10000),"basis_points")
    return Version(v["version"],v["cohort_epoch"],v["basis_points"])

def load(raw,authority):
    require(type(authority) is Authority and ishex(authority.deployment_digest) and ishex(authority.contract_fingerprint)
            and integer(authority.generation,1,MAX_GENERATION) and ishex(authority.config_sha256),"authority_shape")
    require(type(raw) is bytes and 0<len(raw)<=MAX_BYTES,"config_size")
    require(hexdigest(raw)==authority.config_sha256,"unapproved_config")
    try: v=json.loads(raw.decode("utf-8"),object_pairs_hook=strict_pairs,parse_constant=invalid_constant)
    except Refused:raise
    except (UnicodeError,json.JSONDecodeError,RecursionError,ValueError):raise Refused("malformed_config") from None
    require(keys(v,("schema_version","scope","deployment_digest","contract_fingerprint","generation","head","previous","mode")),"config_shape")
    require(type(v["schema_version"]) is int and v["schema_version"]==1,"schema_version")
    require(v["scope"]==SCOPE,"scope_not_allowed")
    require(ishex(v["deployment_digest"]) and v["deployment_digest"]==authority.deployment_digest,"deployment_mismatch")
    require(ishex(v["contract_fingerprint"]) and v["contract_fingerprint"]==authority.contract_fingerprint,"contract_mismatch")
    require(integer(v["generation"],1,MAX_GENERATION) and v["generation"]==authority.generation,"generation_mismatch")
    require(type(v["mode"]) is str and v["mode"] in ("advance","rollback"),"mode")
    h=version(v["head"]);p=None if v["previous"] is None else version(v["previous"])
    require(p is None or p.version<h.version,"version_order")
    require(v["mode"]!="rollback" or p is not None,"rollback_missing_previous")
    return Config(v["deployment_digest"],v["contract_fingerprint"],v["generation"],h,p,v["mode"])

def validate_successor(old,new):
    # Only same-authority deployment/fingerprint can retain a cohort/version; no cross-deploy bypass.
    require(type(old) is Config and type(new) is Config,"config_instance")
    require((old.deployment_digest,old.contract_fingerprint)==(new.deployment_digest,new.contract_fingerprint),"authority_changed")
    require(new.generation>old.generation,"generation_stale")
    if new.mode=="rollback":
        require(old.mode=="advance" and new.head==old.head and new.previous==old.previous and new.previous is not None,"rollback_not_exact")
    else:
        require(new.head.version>old.head.version and new.previous==old.selected(),"advance_not_exact")
    return new

def frame(parts):
    return b"".join(len(p).to_bytes(4,"big")+p for p in parts)
def bucket(c,v,cohort_key):
    require(type(cohort_key) is bytes and len(cohort_key)==32,"invalid_cohort_key")
    # cohort_key must be a trusted service pseudonym, never raw actor/tenant identifier.
    digest=hashlib.sha256(frame([b"aip.rollout.cohort.v1",bytes.fromhex(c.deployment_digest),
        bytes.fromhex(c.contract_fingerprint),SCOPE.encode(),bytes.fromhex(v.cohort_epoch),cohort_key])).digest()
    return (int.from_bytes(digest[:8],"big")*10000)>>64

def evaluate(c,cohort_key):
    require(type(c) is Config,"config_instance")
    v=c.selected();require(v is not None,"rollback_missing_previous")
    return Decision(v.version,"compact_diagnostics" if bucket(c,v,cohort_key)<v.basis_points else "baseline")
def pin(c,cohort_key):
    d=evaluate(c,cohort_key);v=c.selected()
    return JobPin(c.deployment_digest,c.contract_fingerprint,v.version,v.digest(),d.variant)
def resume(c,p):
    require(type(c) is Config and type(p) is JobPin,"pin_shape")
    require((c.deployment_digest,c.contract_fingerprint)==(p.deployment_digest,p.contract_fingerprint),"pin_authority_mismatch")
    require(integer(p.version,1,MAX_GENERATION) and ishex(p.version_digest) and p.variant in ("baseline","compact_diagnostics"),"pin_shape")
    v=next((v for v in (c.head,c.previous) if v is not None and v.version==p.version),None)
    require(v is not None and v.digest()==p.version_digest,"pin_version_unavailable")
    require((v.basis_points!=0 or p.variant=="baseline") and (v.basis_points!=10000 or p.variant=="compact_diagnostics"),"pin_variant_invalid")
    return Decision(p.version,p.variant)
