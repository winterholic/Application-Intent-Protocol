import json,csv,hashlib
from pathlib import Path
D=Path(__file__).parent;H=D/'historical'
old=list(csv.DictReader(open(H/'source171.csv')));source={(r['workload'],r['case_id']):r['aip_source_level_label'] for r in old};rows=[]
for workload,n in [('SaaS',19),('Community',68),('Teamdocs',84),('Orders',21)]:
 p=H/(workload+'-results.json');cases=json.load(open(p));assert len(cases)==n and len({x['id'] for x in cases})==n
 sha=hashlib.sha256(p.read_bytes()).hexdigest()
 for x in cases:
  lit=x.get('response_match_literal_ids',x.get('response_match'))
  log=x.get('response_match_logical_ids',x.get('response_match'))
  bl=x.get('business_state_literal_match',x.get('business_state_match'))
  bg=x.get('business_state_logical_match',x.get('business_state_match'))
  assert None not in (lit,log,bl,bg)
  rows.append({'workload':workload,'case_id':x['id'],'actual_native_status':'ACTUAL_DIRECT_MEASURED','source_label':source.get((workload,x['id']),'NOT_RECLASSIFIED'),'literal_response':lit,'logical_response':log,'literal_business':bl,'logical_business':bg,'source_file':p.name,'sha256':sha})
p=H/'storefront76.json';sf=json.load(open(p));assert len(sf)==76
for x in sf:
 assert x['actual_native_status']=='NOT_RUN_MANAGED_WORKER_GATE'
 rows.append({'workload':'Storefront','case_id':x['id'],'actual_native_status':'UNVERIFIED_MANAGED_NOT_RUN','source_label':x['source_level'],'literal_response':'','logical_response':'','literal_business':'','logical_business':'','source_file':p.name,'sha256':hashlib.sha256(p.read_bytes()).hexdigest()})
assert len(rows)==len({(x['workload'],x['case_id']) for x in rows})==268
actual=[x for x in rows if x['actual_native_status']=='ACTUAL_DIRECT_MEASURED'];assert len(actual)==192
tot={k:sum(bool(x[k]) for x in actual) for k in ['literal_response','logical_response','literal_business','logical_business']};assert tot=={'literal_response':180,'logical_response':184,'literal_business':174,'logical_business':192}
assert sum(x['literal_response'] and x['literal_business'] for x in actual)==168 and sum(x['logical_response'] and x['logical_business'] for x in actual)==184
with open(D/'historical268.csv','w',newline='') as f:
 w=csv.DictWriter(f,fieldnames=list(rows[0]));w.writeheader();w.writerows(rows)
print('HISTORICAL 268: 192 ACTUAL_DIRECT_MEASURED, 76 UNVERIFIED_MANAGED_NOT_RUN; no denominator change; original per-case measured totals exact',tot)
