import ast,json,csv,re,hashlib
from pathlib import Path
from collections import Counter
R=Path(__file__).resolve().parent;I=R/'inputs';F=I/'frameworks/storefront';A=I/'aip/product/tests/fixtures/expr-apps/storefront'
G='backend_glue';M='mixed_policy_data_handler';D='explicit_input_dto';S='data_model_schema';SEED='fixture_setup_seed';O='fixture_state_oracle';C='configuration_dependency_manifest';T='test_scenario';DEF='aip_definition';E='extension';CTRL='fixture_only_local_control';SH='dependency_lock'
def sha(b):return hashlib.sha256(b).hexdigest()
def blob(b):return hashlib.sha1(b'blob '+str(len(b)).encode()+b'\0'+b).hexdigest()
def counts(b,spans):
    lines=b.decode().splitlines()
    assert [i for lo,hi,_ in spans for i in range(lo,hi+1)]==list(range(1,len(lines)+1)),'gapped/overlapping spans'
    c=Counter()
    for lo,hi,r in spans:c[r]+=sum(bool(v.strip()) for v in lines[lo-1:hi])
    return dict(c)
def verify_manifest(root,manifest):
    assert set(manifest)=={str(p.relative_to(root)) for p in (root/'inputs').rglob('*') if p.is_file()},'missing/extra file'
    assert all(sha((root/p).read_bytes())==h for p,h in manifest.items()),'source hash mismatch'
def validate_cases(cases):
    ids=[x['id'] for x in cases]
    assert len(ids)==76 and len(set(ids))==76,'wrong denominator'
    return ids
def markers(text,ids,framework):
    seen=re.findall(r'PASS ([A-Za-z0-9_-]+) http\+body\+full-state',text)
    assert seen==ids,'missing/extra/order marker'
    assert ('BUILD SUCCESS' in text if framework=='Spring' else re.search(r'^OK$',text,re.M)),'missing terminal success'
    return len(seen)
def worker_check(c):
    assert c['ok'] and c['workers']['required'] is True,'worker requirement lost'
    assert {(x['name'],x['implementation'],x['kind']) for x in c['workers']['extensions']}=={('Order.checkout','storefront.checkout','write'),('Order.probeJson','storefront.probeJson','write'),('Order.cancelAndRestock','storefront.cancelAndRestock','write')},'wrong worker manifest'
def case_class(c):
    p=c['path'];method=c['method']
    if p=='/checkout':return 'L4_SOURCE_ONLY','Order.checkout'
    if p=='/probe-json':return 'L4_SOURCE_ONLY','Order.probeJson'
    if method=='POST' and re.fullmatch('/orders/[0-9]+/cancel',p):return 'L4_SOURCE_ONLY','Order.cancelAndRestock'
    if p=='/payment-callback':return 'L2_SOURCE_ONLY_DEPENDS_ON_MANAGED_PREVIOUS_STATE','Payment.create + Order.pay bundle'
    if p.startswith('/internal/'):return 'L2_SOURCE_ONLY_INTERNAL_REFUSAL','declared internal transition not publicly exposed'
    return 'L2_SOURCE_ONLY_DEPENDS_ON_MANAGED_PREVIOUS_STATE','declared read/create/policy/transition'
def measure():
    verify_manifest(R,json.load(open(R/'input-sha256.json')))
    items=[]; roles={}
    def add(p,fw,spans=None,whole=None):
        b=p.read_bytes();spans=spans or [(1,len(b.decode().splitlines()),whole)]
        c=counts(b,spans);roles.setdefault(fw,Counter()).update(c);items.append(dict(path=str(p.relative_to(R)),framework=fw,sha256=sha(b),git_blob=blob(b),ranges=spans,counts=c))
    add(F/'fastapi_storefront.py','FastAPI',[(1,11,G),(12,28,D),(29,32,G),(33,38,S),(39,41,SEED),(42,67,G),(68,175,M),(176,182,CTRL),(183,189,O)])
    add(F/'django_storefront.py','Django',[(1,3,G),(4,7,C),(8,12,G),(13,52,S),(53,61,SEED),(62,100,G),(101,210,M),(211,215,CTRL),(216,221,G),(222,230,O)])
    add(F/'nest_storefront.cjs','Nest',[(1,14,G),(15,20,S),(21,23,SEED),(24,63,G),(64,70,M),(71,77,G),(78,180,M),(181,185,CTRL),(186,205,G)])
    sp=F/'spring';j=sp/'src/main/java/g06/storefront'
    add(j/'StorefrontApp.java','Spring',whole=G)
    add(j/'StorefrontController.java','Spring',[(1,21,G),(22,22,CTRL),(23,24,G)])
    add(j/'Entities.java','Spring',whole=S)
    add(j/'StorefrontService.java','Spring',[(1,48,G),(49,166,M),(167,171,CTRL),(172,172,M)])
    for f,r in [('schema.sql',S),('data.sql',SEED),('application.properties',C)]:add(sp/'src/main/resources'/f,'Spring',whole=r)
    for f,r in [('pom.xml',C),('generate_expected.py',T),('src/test/java/g06/storefront/StorefrontTest.java',T)]:add(sp/f,'Spring',whole=r)
    for f,fw in [('test_storefront.py','FastAPI'),('test_django_storefront.py','Django'),('test_nest_storefront.py','Nest'),('contract.py','normalized_shared')]:add(F/f,fw,whole=T)
    for f in ['django-lts/requirements.hashes','nest/package.json','nest/package-lock.json']:add(I/'frameworks'/f,'shared_dependencies',whole=C if f.endswith('package.json') else SH)
    for f,r in [('storefront.aip',DEF),('extensions/storefront.mjs',E),('scenario.ts',T),('seed.sql',SEED)]:add(A/f,'AIP',whole=r)
    pin=json.load(open(R/'current-pins.json'));pind={x['path']:x['sha'] for x in pin['paths']}
    assert all(blob((I/'aip'/p).read_bytes())==h for p,h in pind.items())
    cases=json.load(open(F/'cases.json'))['cases'];ids=validate_cases(cases)
    pins=json.load(open(F/'cases.json'))['pins'];assert pins['storefront.aip']==pind['product/tests/fixtures/expr-apps/storefront/storefront.aip']
    worker_check(json.load(open(R/'native-definition-check.log')))
    results=[dict(id=c['id'],source=c['source'],method=c['method'],path=c['path'],source_level=case_class(c)[0],declared_path=case_class(c)[1],actual_native_status='NOT_RUN_MANAGED_WORKER_GATE') for c in cases]
    by=Counter(x['source_level'] for x in results);assert by['L4_SOURCE_ONLY']==36 and sum(by.values())==76
    framework_markers={}
    for fw,f in [('FastAPI','run.log'),('Django','django-first-run.log'),('Nest','nest-first-run.log'),('Spring','spring/first-run.log')]:framework_markers[fw]=markers((F/f).read_text(),ids,fw)
    prior=json.load(open(I/'prior/audit.json'));assert prior['totals']['cases']==192 and prior['storefront_native_not_run']==76 and prior['prior_all_five_framework_markers']==1072
    # Count explicitly shared fields between Order-family Checkout and Empty input DTO declarations. Other repeated field names span different resources.
    tree=ast.parse((F/'fastapi_storefront.py').read_text())
    dto={x.name:{s.target.id for s in x.body if isinstance(s,ast.AnnAssign) and isinstance(s.target,ast.Name)} for x in tree.body if isinstance(x,ast.ClassDef)}
    overlap=sorted(dto['Checkout']&dto['Empty']);assert overlap==['owner']
    report={'current_main':pin['sha'],'storefront_unique_cases':76,'framework_markers':framework_markers,'source_classes':dict(by),'direct_worker_required':True,'managed_worker_count_observed':None,'native_storefront_executed':0,'native_storefront_same_case_result':None,'prior_direct_unique_cases':192,'all_five_unique_cases':268,'all_five_prior_framework_marker_assertions':1072,'source_roles':{k:dict(v) for k,v in roles.items()},'explicit_repeat':{'FastAPI.Order-family.Checkout_vs_Empty':overlap,'other_frameworks':'inline/map DTO repetition not separately measurable'},'scope':'source-only Storefront; no worker runtime or provider; no inferred parity, timing/token, productivity percentage or WBS update'}
    (R/'inventory.json').write_text(json.dumps(items,indent=2));(R/'case-source-crosswalk.json').write_text(json.dumps(results,indent=2));(R/'result.json').write_text(json.dumps(report,indent=2));return report
if __name__=='__main__':print(json.dumps(measure(),indent=2))
