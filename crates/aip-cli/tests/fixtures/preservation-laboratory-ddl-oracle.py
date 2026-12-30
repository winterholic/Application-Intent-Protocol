"""Bounded DB-only oracle; uses exact generated PoC DDL in one owned database."""
import concurrent.futures,json,os,subprocess,threading,uuid
from urllib.parse import urlsplit,urlunsplit
from pathlib import Path
admin=os.environ["AIP_TEST_ADMIN_URL"]
test=os.environ["AIP_TEST_DATABASE_URL"]
a,t=urlsplit(admin),urlsplit(test)
assert a.hostname==t.hostname=="127.0.0.1" and a.port==t.port and a.username==t.username and a.username and a.path=="/postgres" and t.path.startswith("/aip_test_")
name="aip_test_preservation_"+uuid.uuid4().hex[:16]
db=urlunsplit((a.scheme,a.netloc,"/"+name,"",""))
def query(sql,dsn=db,check=True):
    r=subprocess.run(["psql","-X","-qAt","-v","ON_ERROR_STOP=1","-d",dsn],input="\\set VERBOSITY verbose\n"+sql,encoding="utf-8",capture_output=True,timeout=30)
    if check: assert r.returncode==0,r.stderr
    return r
def one(sql):return query(sql).stdout.strip()
assert query("SELECT count(*) FROM pg_database WHERE datname='"+name+"';",admin).stdout.strip()=="0"
query("CREATE DATABASE "+name+";",admin)
try:
    p=json.loads(Path(__file__).with_name("preservation-laboratory-plan.json").read_text())
    query("BEGIN;\n"+";\n".join(p["ddl"])+";\nCOMMIT;")
    u=lambda n:str(uuid.UUID(int=n))
    people=[u(i) for i in range(1,6)]; lab,other=u(10),u(11)
    query("BEGIN; INSERT INTO conservator(id,display_name) VALUES "+",".join("('"+person+"','Fictional technician "+str(i)+"')" for i,person in enumerate(people))+"; "
          +f"INSERT INTO laboratory(id,label) VALUES('{lab}','Preservation'),('{other}','Optical');"
          +f"INSERT INTO lab_duty(id,laboratory_id,technician_id,rank,on_shift,admitted_at) VALUES ('{u(20)}','{lab}','{people[0]}','CUSTODIAN',true,now()),('{u(21)}','{lab}','{people[1]}','CURATOR',true,now()),('{u(22)}','{lab}','{people[2]}','TRAINEE',true,now()),('{u(23)}','{other}','{people[3]}','CUSTODIAN',true,now()); COMMIT;")
    second=query(f"UPDATE lab_duty SET rank='CUSTODIAN' WHERE id='{u(21)}';",check=False)
    assert second.returncode and "23505" in second.stderr,second.stderr
    zero=query(f"BEGIN; UPDATE lab_duty SET rank='CURATOR' WHERE id='{u(20)}'; COMMIT;",check=False)
    assert zero.returncode and "P0001" in zero.stderr,zero.stderr
    assert one(f"SELECT count(*) FROM lab_duty WHERE laboratory_id='{lab}' AND rank='CUSTODIAN';")=="1"
    query(f"BEGIN; UPDATE lab_duty SET rank='CURATOR' WHERE id='{u(20)}'; UPDATE lab_duty SET rank='CUSTODIAN' WHERE id='{u(21)}'; COMMIT;")
    assert one(f"SELECT technician_id FROM lab_duty WHERE laboratory_id='{lab}' AND rank='CUSTODIAN';")==people[1]
    print("exactly-one: duplicate 23505 and zero-at-commit P0001 refused, atomic transfer accepted")
    ids=[u(n) for n in range(30,35)]
    query("INSERT INTO bench_reservation(id,laboratory_id,booked_by_id,label) VALUES "+",".join(f"('{x}','{lab}','{people[0]}','Surface {i}')" for i,x in enumerate(ids))+";")
    barrier=threading.Barrier(5)
    def allocate(x):
        barrier.wait(timeout=5)
        r=query(f"UPDATE bench_reservation SET active=true WHERE id='{x}';",check=False)
        if r.returncode: assert "P0001" in r.stderr and "bench_reservation__cap" in r.stderr,r.stderr
        return x,r.returncode==0
    with concurrent.futures.ThreadPoolExecutor(max_workers=5) as pool: results=list(pool.map(allocate,ids))
    won=[x for x,y in results if y];lost=[x for x,y in results if not y]
    assert (len(won),len(lost))==(3,2),results
    assert one(f"SELECT count(*) FROM bench_reservation WHERE laboratory_id='{lab}' AND active;")=="3"
    query(f"UPDATE bench_reservation SET active=false WHERE id='{won[0]}'; UPDATE bench_reservation SET active=true WHERE id='{lost[0]}';")
    assert one(f"SELECT count(*) FROM bench_reservation WHERE laboratory_id='{lab}' AND active;")=="3"
    query(f"INSERT INTO bench_reservation(id,laboratory_id,booked_by_id,label,active) VALUES ('{u(40)}','{other}','{people[3]}','Independent',true);")
    assert one(f"SELECT count(*) FROM bench_reservation WHERE laboratory_id='{other}' AND active;")=="1"
    print("native concurrent cap: 3 accepted, 2 rejected, reallocation succeeds and independent lab unaffected")
finally:
    query("DROP DATABASE "+name+" WITH (FORCE);",admin)
    assert query("SELECT count(*) FROM pg_database WHERE datname='"+name+"';",admin).stdout.strip()=="0"
    print("exact owned DB removed")
