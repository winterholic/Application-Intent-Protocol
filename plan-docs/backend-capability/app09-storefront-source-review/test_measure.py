import copy,json,tempfile
from pathlib import Path
from measure import counts,verify_manifest,validate_cases,markers,worker_check,case_class,sha,F,R
def refuses(label,fn):
    try:fn()
    except AssertionError:print('PASS refused',label)
    else:raise AssertionError(f'accepted malformed {label}')
case=json.load(open(F/'cases.json'))['cases'];ids=validate_cases(case)
source=(F/'run.log').read_text()
assert markers(source,ids,'FastAPI')==76
refuses('missing case',lambda:validate_cases(case[:-1]))
refuses('duplicate case',lambda:validate_cases(case[:-1]+[case[0]]))
refuses('missing marker',lambda:markers(source.replace('PASS json-0 http+body+full-state','MISSING',1),ids,'FastAPI'))
refuses('extra marker',lambda:markers(source+'\nPASS fake http+body+full-state\n',ids,'FastAPI'))
refuses('reordered markers',lambda:markers(source.replace('PASS json-0 ','PASS TEMP ',1).replace('PASS json-1 ','PASS json-0 ',1).replace('PASS TEMP ','PASS json-1 ',1),ids,'FastAPI'))
refuses('missing terminal success',lambda:markers(source.replace('\nOK\n','\nNOT_OK\n'),ids,'FastAPI'))
refuses('overlap count ranges',lambda:counts(b'a\nb\n',[(1,2,'a'),(2,2,'b')]))
refuses('gap count ranges',lambda:counts(b'a\nb\nc\n',[(1,1,'a'),(3,3,'b')]))
with tempfile.TemporaryDirectory() as d:
    t=Path(d);(t/'inputs').mkdir();p=t/'inputs/a';p.write_bytes(b'a')
    m={'inputs/a':sha(b'a')};verify_manifest(t,m)
    p.write_bytes(b'b');refuses('tampered file hash',lambda:verify_manifest(t,m))
    p.write_bytes(b'a');(t/'inputs/b').write_bytes(b'b');refuses('extra file',lambda:verify_manifest(t,m))
c=json.load(open(R/'native-definition-check.log'));worker_check(c)
b=copy.deepcopy(c);b['workers']['required']=False;refuses('worker requirement removed',lambda:worker_check(b))
b=copy.deepcopy(c);b['workers']['extensions'].pop();refuses('extension omitted',lambda:worker_check(b))
assert case_class({'method':'POST','path':'/orders/1/cancel'})==('L4_SOURCE_ONLY','Order.cancelAndRestock')
assert case_class({'method':'POST','path':'/internal/cancel'})[0]=='L2_SOURCE_ONLY_INTERNAL_REFUSAL'
assert case_class({'method':'POST','path':'/payment-callback'})[0]=='L2_SOURCE_ONLY_DEPENDS_ON_MANAGED_PREVIOUS_STATE'
print('PASS precise route classification controls')
