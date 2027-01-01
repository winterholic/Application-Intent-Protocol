"""Private JSONB shape differential -- not product runtime proof.

--manifest-only runs without Rust or PG. --native requires checksum-pinned
private oracle executable and explicitly allocated disposable UTF8 loopback
DB aip_structured_domain. Only temp tables in rolled-back transactions.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess

MAX_SAFE = 9_007_199_254_740_991


def compact(value):
    return json.dumps(value, ensure_ascii=True, separators=(",", ":"))


def descriptor(fields):
    return "Record<" + compact(sorted(fields, key=lambda field: field[0])) + ">"


NESTED = descriptor([["active", False, "Bool"], ["samples", False, "List<Int,4>"]])
RECORD = descriptor([["backup", True, NESTED + "?"], ["label", False, "Text"], ["meta", False, NESTED], ["note", True, "Text?"], ["required", False, "Text?"], ["tag", True, "Text"]])
BASE = {"label": "ice", "meta": {"active": True, "samples": [1, -1, 0]}, "required": None}
CASES = []


def case(name, ty, raw, accepted, pg, *, physical="jsonb", expected=None, lexical=False):
    assert pg in ("OK", "23514", "INPUT_ERROR", "UNRATIFIED", "NOT_APPLICABLE")
    assert physical in ("jsonb", "sql-null", "none")
    CASES.append(dict(name=name, ty=ty, raw=raw, accepted=accepted, pg=pg,
                      physical=physical, expected=expected, lexical=lexical))


def val(name, ty, value, accepted, **kwargs):
    case(name, ty, compact(value), accepted, "OK" if accepted else "23514",
         expected=value if accepted else None, **kwargs)


for nullable in (False, True):
    suffix = "?" if nullable else ""
    tag = "nullable" if nullable else "required"
    lt = "List<Int,4>" + suffix
    for name, value, ok in [
        ("empty", [], True), ("ordered", [2,-1,2,0], True),
        ("max-minus-one", [-MAX_SAFE,0,MAX_SAFE], True), ("over-limit", [0]*5, False),
        ("unsafe-positive", [MAX_SAFE+1], False), ("unsafe-negative", [-MAX_SAFE-1], False),
        ("bool", [True], False), ("string", ["1"], False), ("null-item", [None], False),
        ("wrong-shape", {"0":1}, False),
    ]:
        val(f"{tag}-list-{name}",lt,value,ok)
    case(tag+"-list-sql-null",lt,"null",nullable,"OK" if nullable else "23514",physical="sql-null")
    # Same wire root null maps to SQL NULL, not physical JSONB null.
    case(tag+"-list-json-null",lt,"null",nullable,"23514",lexical=True)
    rt = RECORD + suffix
    for name, value, ok in [
        ("optional-absent",BASE,True),("optional-null",{**BASE,"note":None},True),
        ("optional-value",{**BASE,"note":"ok"},True),
        ("optional-nonnull-value",{**BASE,"tag":"tagged"},True),
        ("optional-nonnull-null",{**BASE,"tag":None},False),
        ("optional-nonnull-wrong-type",{**BASE,"tag":3},False),
        ("optional-nested-null",{**BASE,"backup":None},True),
        ("optional-nested-value",{**BASE,"backup":{"active":False,"samples":[]}},True),
        ("optional-nested-extra",{**BASE,"backup":{"active":False,"samples":[],"extra":1}},False),
        ("optional-nested-missing",{**BASE,"backup":{"active":False}},False),
        ("required-missing",{k:v for k,v in BASE.items() if k!="required"},False),
        ("required-value",{**BASE,"required":"ready"},True),
        ("required-nullable-invalid",{**BASE,"required":5},False),
        ("extra-key",{**BASE,"extra":9},False),("optional-invalid",{**BASE,"note":[]},False),
        ("required-nonnullable-null",{**BASE,"label":None},False),
        ("nested-extra",{**BASE,"meta":{"active":True,"samples":[],"extra":True}},False),
        ("nested-missing",{**BASE,"meta":{"active":True}},False),
        ("nested-limit",{**BASE,"meta":{"active":False,"samples":[0]*5}},False),
        ("nested-wrong-bool",{**BASE,"meta":{"active":1,"samples":[]}},False),
        ("wrong-shape",[],False),
    ]:
        val(f"{tag}-record-{name}",rt,value,ok)
    case(tag+"-record-sql-null",rt,"null",nullable,"OK" if nullable else "23514",physical="sql-null")
    case(tag+"-record-json-null",rt,"null",nullable,"23514",lexical=True)

val("list-max64","List<Int,64>",list(range(64)),True)
val("list-over64","List<Int,64>",list(range(65)),False)
val("bool-list","List<Bool,4>",[True,False,True],True)
val("bool-list-number","List<Bool,4>",[0,1],False)
for n in (4095,4096,4097):
    value = "é"*(n//2)+"a"*(n%2)
    assert len(value.encode("utf-8")) == n
    val(f"text-utf8-{n}","List<Text,2>",[value],n<=4096)
    val(f"record-text-utf8-{n}",RECORD,{**BASE,"label":value},n<=4096)
val("text-empty","List<Text,2>",["","雪☀"],True)
val("text-number","List<Text,2>",[1],False)
val("text-bool","List<Text,2>",[True],False)
case("text-nul","List<Text,2>",'["\\u0000"]',False,"INPUT_ERROR",lexical=True)
case("text-unpaired-surrogate","List<Text,2>",'["\\uD800"]',False,"INPUT_ERROR",lexical=True)
# Locked serde_json1.0.157 parser de.rs uses f64 for decimal/exponent/-0;
# existing valid_list requires as_i64. PG JSONB can normalize differently.
# Unratified observations are intentionally neither PASS nor failure of an
# agreed public lexeme contract. Do not change existing DTO acceptance.
case("numeric-fraction","List<Int,4>","[1.25]",False,"23514")
case("numeric-integral-decimal-spelling","List<Int,4>","[1.0]",False,"23514",lexical=True)
case("numeric-integral-exponent-spelling","List<Int,4>","[1e0]",False,"UNRATIFIED",expected=[1],lexical=True)
case("numeric-safe-extreme-exponent","List<Int,4>","[9007199254740991e0]",False,"UNRATIFIED",expected=[MAX_SAFE],lexical=True)
case("numeric-unsafe-extreme-exponent","List<Int,4>","[9007199254740992e0]",False,"23514",lexical=True)
case("numeric-negative-zero-spelling","List<Int,4>","[-0]",False,"UNRATIFIED",expected=[0],lexical=True)
case("numeric-extreme","List<Int,4>","[9223372036854775808]",False,"23514")
for name, ty in [("bad-list-bound-zero","List<Int,0>"),("bad-list-bound-65","List<Int,65>"),
                 ("bad-list-element","List<Float,4>"),("bad-double-nullability","List<Int,4>??"),
                 ("opaque-json-not-structured","Json?"),("unknown-record-key",'Record<[["bad key",false,"Text"]]>'),
                 ("unsorted-record",'Record<[["z",false,"Text"],["a",false,"Bool"]]>'),
                 ("empty-record",descriptor([])),
                 ("too-many-record-fields",descriptor([[f"key{i}",False,"Bool"] for i in range(9)])),
                 ("duplicate-record-key",descriptor([["same",False,"Text"],["same",True,"Int"]])),
                 ("nested-list-over-limit",descriptor([["samples",False,"List<Int,9>"]])),
                 ("third-level-record",descriptor([["top",False,descriptor([["middle",False,NESTED]])]]))]:
    case(name,ty,"null",False,"NOT_APPLICABLE",physical="none")
assert len(CASES)==len({c["name"] for c in CASES})


def run_oracle():
    path = Path(os.environ["AIP_STRUCTURED_ORACLE_BIN"])
    assert path.is_absolute() and path.is_file()
    assert hashlib.sha256(path.read_bytes()).hexdigest() == os.environ["AIP_STRUCTURED_ORACLE_BIN_SHA256"]
    r = subprocess.run([str(path)],input="\n".join(compact(c) for c in CASES)+"\n",text=True,capture_output=True,timeout=60,check=True)
    assert not r.stderr
    results = [json.loads(line) for line in r.stdout.splitlines()]
    assert [r["name"] for r in results] == [c["name"] for c in CASES]
    return results


def exact_json_equal(left, right):
    # Python equality conflates True with 1 and integer 1 with float 1.0.
    # Canonical member ordering is irrelevant, numeric and boolean types are not.
    return json.dumps(left,ensure_ascii=True,separators=(",",":"),sort_keys=True) == json.dumps(right,ensure_ascii=True,separators=(",",":"),sort_keys=True)


def postgres_probe(c, check, operation):
    assert operation in ("insert","update")
    port = os.environ["AIP_STRUCTURED_DB_PORT"]
    assert port.isdigit() and 1024 <= int(port) <= 65535
    psql = os.environ.get("AIP_STRUCTURED_PSQL","psql")
    user = os.environ.get("AIP_STRUCTURED_DB_USER","agent")
    initial = compact(BASE if c["ty"].startswith("Record<") else [])
    expr = "NULL" if c["physical"]=="sql-null" else ":'payload'::jsonb"
    mutation = f"INSERT INTO pg_temp.aip_structured_domain VALUES (2,{expr});" if operation=="insert" else f"UPDATE pg_temp.aip_structured_domain SET payload={expr} WHERE id=1;"
    row = 2 if operation=="insert" else 1
    # Binding only through psql quoted variables; SQL CHECK is generated by
    # canonical descriptor owner/constant physical identifier, not raw values.
    sql = f"""\\set ON_ERROR_STOP on
BEGIN;
SELECT 'ENCODING=' || current_setting('server_encoding');
CREATE TEMP TABLE aip_structured_domain(id integer PRIMARY KEY,payload jsonb CHECK ({check})) ON COMMIT DROP;
INSERT INTO pg_temp.aip_structured_domain VALUES(1, :'initial'::jsonb);
SAVEPOINT candidate;
\\set ON_ERROR_STOP off
{mutation}
\\echo PROBE_SQLSTATE=:SQLSTATE
\\if :ERROR
\\set ON_ERROR_STOP on
ROLLBACK TO SAVEPOINT candidate;
\\else
\\set ON_ERROR_STOP on
SELECT 'PROBE_VALUE=' || json_build_object('value',payload,'sqlNull',payload IS NULL)::text FROM pg_temp.aip_structured_domain WHERE id={row};
ROLLBACK TO SAVEPOINT candidate;
\\endif
SELECT 'AFTER=' || json_agg(json_build_array(id,payload) ORDER BY id)::text FROM pg_temp.aip_structured_domain;
ROLLBACK;
"""
    call = [psql,"-X","-qAt","-h","127.0.0.1","-p",port,"-U",user,"-d","aip_structured_domain",
            "-v","VERBOSITY=verbose","-v",f"initial={initial}","-v",f"payload={c['raw']}"]
    r = subprocess.run(call,input=sql,text=True,capture_output=True,timeout=20,check=False)
    assert r.returncode==0,(c["name"],operation,r.returncode,r.stdout,r.stderr)
    lines = r.stdout.splitlines()
    assert "ENCODING=UTF8" in lines,(c["name"],lines)
    state = [line.split("=",1)[1] for line in lines if line.startswith("PROBE_SQLSTATE=")]
    assert len(state)==1,(c["name"],operation,lines)
    after = [json.loads(line.split("=",1)[1]) for line in lines if line.startswith("AFTER=")]
    assert exact_json_equal(after,[[[1,json.loads(initial)]]]),(c["name"],operation,after)
    vals = [json.loads(line.split("=",1)[1]) for line in lines if line.startswith("PROBE_VALUE=")]
    assert len(vals)==(1 if state[0]=="00000" else 0),(c["name"],operation,vals)
    return state[0],vals[0] if vals else None


def native():
    results = run_oracle()
    counts = dict(oracle_cases=0,physical_operations=0,expected_observations=0,unresolved_lexical_observations=0)
    for c,r in zip(CASES,results):
        assert r["accepted"]==c["accepted"],(c["name"],r)
        counts["oracle_cases"]+=1
        if c["pg"]=="NOT_APPLICABLE":
            assert r["check"] is None and r["maxWireBytes"] is None,r
            continue
        assert isinstance(r["check"],str) and r["maxWireBytes"]>0
        for operation in ("insert","update"):
            state,value = postgres_probe(c,r["check"],operation)
            counts["physical_operations"]+=1
            if c["pg"]=="UNRATIFIED":
                # Whether the equivalent lexical spelling passes the physical
                # contract is unratified; unrelated DB error is never success.
                assert state in ("00000","23514"),(c["name"],operation,state)
                if state=="00000":
                    assert exact_json_equal(value,{"value":c["expected"],"sqlNull":False}),(c["name"],operation,value)
                counts["unresolved_lexical_observations"]+=1
            else:
                good = (state=="00000" if c["pg"]=="OK" else state in ("22P05","22P02") if c["pg"]=="INPUT_ERROR" else state==c["pg"])
                assert good,(c["name"],operation,state)
                counts["expected_observations"]+=1
                if c["pg"]=="OK":
                    assert exact_json_equal(value,{"value":c["expected"],"sqlNull":c["physical"]=="sql-null"}),(c["name"],operation,value)
            print(compact(dict(name=c["name"],operation=operation,expected=c["pg"],state=state,sqlValue=value)),flush=True)
    print(compact(counts),flush=True)


if __name__=="__main__":
    parser = argparse.ArgumentParser()
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--manifest-only",action="store_true")
    mode.add_argument("--native",action="store_true")
    args = parser.parse_args()
    if args.manifest_only:
        print(compact(dict(cases=len(CASES),physicalCases=sum(c["physical"]!="none" for c in CASES),
                           unratifiedLexicalCases=sum(c["pg"]=="UNRATIFIED" for c in CASES),
                           manifestSha256=hashlib.sha256(compact(CASES).encode()).hexdigest(),result="SOURCE_PLAN_ONLY")))
    else:
        native()
