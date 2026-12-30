import json,csv,re,hashlib
from pathlib import Path
from collections import Counter
R=Path(__file__).resolve().parent;I=R/'inputs';P=I/'prior';N=I/'native'
G='backend_glue';M='mixed_policy_data_handler';D='explicit_input_dto';S='data_model_schema';F='fixture_setup_seed';O='fixture_state_oracle';C='configuration_dependency_manifest';T='test_scenario';A='aip_definition'
def spans(*r):return r
entries=[]
def count(path,framework,roles=None,whole=None):
    b=path.read_bytes();lines=b.decode().splitlines();roles=roles or [(1,len(lines),whole)];assert [i for lo,hi,_ in roles for i in range(lo,hi+1)]==list(range(1,len(lines)+1))
    c=Counter()
    for lo,hi,role in roles:c[role]+=sum(bool(x.strip()) for x in lines[lo-1:hi])
    entries.append(dict(path=str(path.relative_to(R)),framework=framework,sha256=hashlib.sha256(b).hexdigest(),git_blob=hashlib.sha1(b'blob '+str(len(b)).encode()+b'\0'+b).hexdigest(),roles=roles,counts=dict(c)));return c
o=P/'orders'
count(o/'fastapi_orders.py','FastAPI',spans((1,11,G),(12,24,D),(25,28,G),(29,33,S),(34,36,F),(37,50,G),(51,93,M),(94,98,O)))
count(o/'django_orders.py','Django',spans((1,3,G),(4,7,C),(8,12,G),(13,50,S),(51,59,F),(60,68,G),(69,92,G),(93,140,M),(141,146,G),(147,156,O)))
count(o/'nest_orders.cjs','Nest',spans((1,14,G),(15,19,S),(20,22,F),(23,59,G),(60,103,M),(104,117,G)))
sp=o/'spring';j=sp/'src/main/java/g06/orders'
for f in ['OrdersApp.java','OrdersController.java']:count(j/f,'Spring',whole=G)
count(j/'Entities.java','Spring',whole=S)
count(j/'OrdersService.java','Spring',spans((1,50,G),(51,104,M)))
for f,role in [('schema.sql',S),('data.sql',F),('application.properties',C)]:count(sp/'src/main/resources'/f,'Spring',whole=role)
count(sp/'pom.xml','Spring',whole=C)
for f in (sp/'src/test/java').rglob('*.java'):count(f,'Spring',whole=T)
for f,fw in [('test_orders.py','FastAPI'),('test_django_orders.py','Django'),('test_nest_orders.py','Nest'),('contract.py','normalized_shared')]:count(o/f,fw,whole=T)
for f,role in [('orders.target.aip',A),('seed.sql',F),('scenario.target-a.ts',T)]:count(N/'Orders'/f,'AIP',whole=role)
roles={}
for row in entries:roles.setdefault(row['framework'],Counter()).update(row['counts'])
prior_inventory=list(csv.DictReader(open(P/'source-role-summary.csv')))
assert len(prior_inventory)>=15
prior_markers=list(csv.DictReader(open(P/'prior-framework-marker-check.csv')))
assert len(prior_markers)==12 and sum(int(r['matched_case_markers']) for r in prior_markers)==684
manifest=json.load(open(R/'input-sha256.json'))
assert set(manifest)=={str(p.relative_to(R)) for p in I.rglob('*') if p.is_file()}
assert all(hashlib.sha256((R/p).read_bytes()).hexdigest()==h for p,h in manifest.items())
summary=[]
for w,n in [('SaaS',19),('Community',68),('Teamdocs',84),('Orders',21)]:
    d=N/w; cases=json.load(open(d/'cases.json'))['cases'];r=json.load(open(d/'case-results.json'));wire=json.load(open(d/'raw-wire.json'))
    assert len(cases)==len(r)==n and [x['id'] for x in cases]==[x['id'] for x in r] and len(set(x['id'] for x in cases))==n
    assert [x['case'] for x in wire if x['role']=='primary']==[x['id'] for x in cases]
    assert all(x['http_status']==200 for x in wire)
    if w!='Orders':
        literal=sum(x['response_match'] for x in r);logical=literal
        business_literal=sum(x['business_state_match'] for x in r);business_logical=business_literal
        exact_literal=sum(x['response_match'] and x['business_state_match'] for x in r);exact_logical=exact_literal
        mismatches=[x['id'] for x in r if not x['response_match']]
    else:
        literal=sum(x['response_match_literal_ids'] for x in r);logical=sum(x['response_match_logical_ids'] for x in r)
        business_literal=sum(x['business_state_literal_match'] for x in r);business_logical=sum(x['business_state_logical_match'] for x in r)
        exact_literal=sum(x['response_match_literal_ids'] and x['business_state_literal_match'] for x in r);exact_logical=sum(x['response_match_logical_ids'] and x['business_state_logical_match'] for x in r)
        mismatches=[x['id'] for x in r if not x['response_match_logical_ids']]
    assert all(x['receipt_key_match'] for x in r)
    summary.append(dict(workload=w,cases=n,wire=len(wire),literal_response=literal,logical_response=logical,literal_business=business_literal,logical_business=business_logical,literal_both=exact_literal,logical_both=exact_logical,mismatches=mismatches))
markers=[]
for w,expected in [('orders',21),('storefront',76)]:
    m=json.load(open(P/w/'cases.json'))['cases'];ids=[x['id'] for x in m];assert len(ids)==expected
    for f,log in [('FastAPI','run.log'),('Django','django-first-run.log'),('Nest','nest-first-run.log'),('Spring','spring/first-run.log')]:
        p=P/w/log
        t=p.read_text();seen=re.findall(r'PASS ([A-Za-z0-9_-]+) http\+body\+full-state',t)
        assert seen==ids,(p,len(seen))
        assert ('BUILD SUCCESS' in t if f=='Spring' else re.search(r'^OK$',t,re.M))
        markers.append(dict(workload=w,framework=f,actual_markers=len(seen),sha256=hashlib.sha256(p.read_bytes()).hexdigest()))
totals={k:sum(r[k] for r in summary) for k in ['cases','wire','literal_response','logical_response','literal_business','logical_business','literal_both','logical_both']}
assert totals=={'cases':192,'wire':200,'literal_response':180,'logical_response':184,'literal_business':174,'logical_business':192,'literal_both':168,'logical_both':184},totals
result={'four_direct':summary,'totals':totals,'orders_source_roles':{k:dict(v) for k,v in roles.items()},'prior_order_storefront_markers':markers,'prior_three_independent_marker_count':684,'prior_all_five_framework_markers':684+sum(x['actual_markers'] for x in markers),'storefront_native_not_run':76,'scope':'fixture-only source inventory; native direct compared, no timing/token/LOC-equivalence or WBS promotion'}
(R/'audit.json').write_text(json.dumps(result,indent=2));(R/'orders-source-roles.json').write_text(json.dumps(entries,indent=2));print(json.dumps(result,indent=2))
