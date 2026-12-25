"""Read-only archive and log reconciliation; does not rerun apps or modify WBS."""
import hashlib,json,re,zipfile
from pathlib import Path
ROOT=Path(__file__).resolve().parent
CONFIG={
 "saas":(19,"cases.json","contract_runner.py",[
  ("FastAPI","AIP-G06-SaaS-baseline-3af20bff.zip","libfile_102c86ae310c81918213bcc27a0f1b2a","run.log"),
  ("Django","AIP-G06-Django-LTS.zip","libfile_192bcccd8e588191a2c6d8ca898dc4f7","django-lts/run.log"),
  ("NestJS","AIP-G06-Nest.zip","libfile_33152e9082bc81918f54c2cc77be1087","nest/run.log"),
  ("Spring Boot/JPA","AIP-G06-Spring.zip","libfile_fd54a5371bf4819183651dfe7361e597","spring/ecj-run2.log")]),
 "community":(68,"community/cases.json","community/contract.py",[
  ("FastAPI","AIP-G06-Community-FastAPI.zip","libfile_f06da9a2bbe08191a60aefb2eeaf39a8","community/run.log"),
  ("Django","AIP-G06-Community-Django.zip","libfile_e36a561c803c81919db7eb5c60df3d8c","community/django-first-run.log"),
  ("NestJS","AIP-G06-Community-Nest.zip","libfile_af00462cac2081918af9692fd0ea15f5","community/nest-first-run.log"),
  ("Spring Boot/JPA","AIP-G06-Community-Spring.zip","libfile_d653b73dad5081919b0b5649b422646c","community/spring/first-run.log")]),
 "teamdocs":(84,"teamdocs/cases.json","teamdocs/contract.py",[
  ("FastAPI","AIP-G06-Teamdocs-FastAPI.zip","libfile_013692c3000481919dfc0fb96b4fc2c3","teamdocs/run.log"),
  ("Django","AIP-G06-Teamdocs-Django.zip","libfile_d7996c8d005881918cae2c5d8d557329","teamdocs/django-first-run.log"),
  ("NestJS","AIP-G06-Teamdocs-Nest.zip","libfile_6f397e9adf9481918932e540c09e20ec","teamdocs/nest-first-run.log"),
  ("Spring Boot/JPA","AIP-G06-Teamdocs-Spring.zip","libfile_1684f123eb0081919fa1b32f69861075","teamdocs/spring/first-run.log")]),
 "orders":(21,"orders/cases.json","orders/contract.py",[
  ("FastAPI","AIP-G06-Orders-FastAPI.zip","libfile_6e81f43cde14819182c299f7b6d91a69","orders/run.log"),
  ("Django","AIP-G06-Orders-Django.zip","libfile_a2c7972148948191b7897581260cf10c","orders/django-first-run.log"),
  ("NestJS","AIP-G06-Orders-Nest.zip","libfile_9803f7f0cf2c8191b7d2fbae30efbdca","orders/nest-first-run.log"),
  ("Spring Boot/JPA","AIP-G06-Orders-Spring.zip","libfile_e877a54398808191b3580b05ea2826db","orders/spring/first-run.log")]),
 "storefront":(76,"storefront/cases.json","storefront/contract.py",[
  ("FastAPI","AIP-G06-Storefront-FastAPI.zip","libfile_611bd29c5a5481918e811174c6f83bb2","storefront/run.log"),
  ("Django","AIP-G06-Storefront-Django.zip","libfile_4cf11fc0bba081918d33b3bbd1b45afa","storefront/django-first-run.log"),
  ("NestJS","AIP-G06-Storefront-Nest.zip","libfile_7bf8db23672c8191b0ce88abfbe5a12d","storefront/nest-first-run.log"),
  ("Spring Boot/JPA","AIP-G06-Storefront-Spring.zip","libfile_8411fb65290881919138d68c97e7d6ab","storefront/spring/first-run.log")])}
def blob(data):return hashlib.sha1(f"blob {len(data)}\0".encode()+data).hexdigest()
def digest(data):return hashlib.sha256(data).hexdigest()
def run():
    report={"kind":"archive-log-reconciliation-not-new-execution","wbsBlob":"41ee7769fac0e6e85aa3c64be6284f6aaa31d888","workloadBasis":"3af20bff90e8e179f794501f7a6ae7682d868e06","workloads":{},"frameworkSequentialExecuted":{}}
    for workload,(count,manifest,runner,rows) in CONFIG.items():
        manifest_data=(ROOT/manifest).read_bytes();runner_data=(ROOT/runner).read_bytes()
        source=json.loads(manifest_data);cases=source["cases"];ids=[c["id"] for c in cases]
        assert len(ids)==count==len(set(ids)),workload
        for c in cases:
            assert {"id","source","actor","method","path","status","body","effect"}<=c.keys(),(workload,c["id"])
        w={"cases":count,"manifest":{"path":manifest,"blob":blob(manifest_data),"sha256":digest(manifest_data)},"oracle":{"path":runner,"blob":blob(runner_data),"sha256":digest(runner_data)},"source_pins":source.get("source_paths",source.get("pins",{})),"frameworks":[]}
        for framework,name,library,logpath in rows:
            p=ROOT/name
            with zipfile.ZipFile(p) as z:
                assert z.testzip() is None,name
                assert z.read(manifest)==manifest_data,(name,"manifest differs")
                assert z.read(runner)==runner_data,(name,"oracle differs")
                log=z.read(logpath).decode()
                actual=[id for id in ids if re.search(r"(?m)(?:^|\s)PASS\s+"+re.escape(id)+r"(?=\s|$)",log)]
                assert actual==ids,(name,set(ids)-set(actual))
                for id in ids:assert len(re.findall(r"(?m)(?:^|\s)PASS\s+"+re.escape(id)+r"(?=\s|$)",log))==1,(name,id,"duplicate")
                if framework=="Spring Boot/JPA":
                    assert "BUILD SUCCESS" in log and "Failures: 0, Errors: 0, Skipped: 0" in log,name
                else:assert re.search(r"(?m)^OK\s*$",log),name
                extra=[]
                if workload=="orders":
                    for group in ["lines-first","take-first"]:
                        assert re.search(r"PASS A7 "+group+r"[^\n]*(?:2 success|2 successes)",log),(name,group)
                        extra.append("A7 "+group+": six simultaneous arrivals,2 success/4 refusal")
                if workload=="storefront":
                    for group in ["S8a","S8b","S8c"]:
                        assert re.search(r"PASS "+group+r"\b",log),(name,group)
                        extra.append(group+" separate concurrent arrival group")
                    assert "PASS local lost-ack" in log and "no retry" in log,name
                    extra.append("local lost-ack explicit receipt reconciliation, no retry")
                w["frameworks"].append({"framework":framework,"archive":name,"libraryId":library,"archiveBytes":p.stat().st_size,"archiveSha256":digest(p.read_bytes()),"actualLog":logpath,"actualLogSha256":digest(z.read(logpath)),"actualSequentialPass":len(actual),"extras":extra})
                report["frameworkSequentialExecuted"][framework]=report["frameworkSequentialExecuted"].get(framework,0)+len(actual)
                print("PASS",workload,framework,count,"byte-identical manifest+oracle, exact named case PASS and successful receipt")
        report["workloads"][workload]=w
    assert sorted(report["frameworkSequentialExecuted"].values())==[268]*4
    report["uniqueNormalizedCases"]=sum(w["cases"] for w in report["workloads"].values())
    report["frameworkCaseExecutions"]=sum(report["frameworkSequentialExecuted"].values())
    report["frameworkCells"]=sum(len(w["frameworks"]) for w in report["workloads"].values())
    assert report["uniqueNormalizedCases"]==268 and report["frameworkCaseExecutions"]==1072 and report["frameworkCells"]==20
    print("PASS 20 workload/framework receipt cells, 268 distinct normalized cases, 1072 framework-case executions")
    return report
if __name__=="__main__":
    (ROOT/"G06-acceptance-audit.json").write_text(json.dumps(run(),indent=2))
