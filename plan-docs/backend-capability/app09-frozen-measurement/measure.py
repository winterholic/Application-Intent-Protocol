import ast,csv,hashlib,json,re
from collections import Counter,defaultdict
from pathlib import Path

ROOT=Path(__file__).resolve().parent
EXPECTED={'SaaS':19,'Community':68,'Teamdocs':84}
FRAMEWORKS={'FastAPI','Django','Nest','Spring'}
APP_CATEGORIES={'aip_definition','extension','backend_glue','mixed_policy_data_handler','explicit_input_dto','data_model_schema'}
OTHER={'fixture_setup_seed','fixture_state_oracle','configuration_dependency_manifest','test_scenario','generated_binding','current_scenario_test_supersedes_basis','alternate_config_not_used','dependency_lock'}
CATEGORIES=APP_CATEGORIES|OTHER
SOURCE_GROUPS={
 'SaaS':{'tenant-read-isolation+field-policy','cross-tenant-negatives','create-relations-and-role-guard','partial-update-optimistic-lock','idempotent-replay-single-effect','transitions-and-role-guards','local-negative-control'},
 'Community':{'draft-publish-hide-restore-lifecycle','comments-offset-aggregates-count-vs-sum','views-counter-and-cursor-feed','moderation-revokes-public-comment-paths-and-restores-visible-only','comments-relations-and-count','draft-visibility-author-only','views-counter-replay','budget-and-cursor-guard-negatives','draft-to-published-bulk-transition','count-vs-sum-visibility-contract'},
 'Teamdocs':{f'D{i}' for i in range(1,11)}
}
def require(ok,msg):
 if not ok:raise ValueError(msg)
def digest(b):return hashlib.sha256(b).hexdigest()
def blob(b):return hashlib.sha1(b'blob '+str(len(b)).encode()+b'\0'+b).hexdigest()
def verify(meta,root=ROOT):
 p=(root/meta['path']).resolve();require(p.is_relative_to(root.resolve()),'out-of-root input')
 b=p.read_bytes();require(digest(b)==meta['sha256'] and blob(b)==meta['git_blob'],'source digest mismatch: '+meta['path'])
 text=b.decode();require(len(text.splitlines())==meta['physical_lines'],'physical line count mismatch')
 return text
def line_counts(text,ranges):
 lines=text.splitlines();labels={}
 for lo,hi,role in ranges:
  require(role in CATEGORIES,'unknown line role')
  require(type(lo) is int and type(hi) is int and 1<=lo<=hi<=len(lines),'line range out of bounds')
  for n in range(lo,hi+1):
   require(n not in labels,'overlapping role range')
   labels[n]=role
 require(len(labels)==len(lines),'unclassified physical source line')
 counts=Counter(labels[i] for i,l in enumerate(lines,1) if l.strip())
 require(sum(counts.values())==sum(bool(l.strip()) for l in lines),'nonblank line inventory mismatch')
 return counts
def validate_cases(rows,workload):
 require(len(rows)==EXPECTED[workload],'fixed denominator changed '+workload)
 ids=[]
 for c in rows:
  require({'id','source','actor','method','path','status','body','effect'}<=c.keys(),'incomplete business case')
  require(isinstance(c['id'],str) and c['id']!='' and c['id'] not in ids,'duplicate or empty business case id')
  require(c['source'] in SOURCE_GROUPS[workload],'unmapped source group '+str(c['source']))
  require(c['method'] in {'GET','POST','PATCH','DELETE'} and isinstance(c['path'],str) and c['path'].startswith('/'),'invalid case request')
  require(type(c['status']) is int and 100<=c['status']<=599,'invalid case status')
  ids.append(c['id'])
 return ids
def validate_log(text,ids,extras=()):
 # Any marker outside declared scope must be explicitly named, never silently removed.
 markers=re.findall(r'(?m)\bPASS ([^\s]+)([^\n]*)',text)
 require([i for i,_ in markers]==list(ids)+list(extras),'missing, repeated, extra or reordered PASS markers')
 for i,tail in markers[:len(ids)]:
  require('http+body+full-' in tail,'missing complete business-state marker: '+i)
 require(bool(re.search(r'(?m)^OK\s*$|BUILD SUCCESS',text)),'missing successful runner completion')
 return len(ids)
SOURCE_REASONS={
 'SaaS':{'tenant-read-isolation+field-policy':'declared organization row and field visibility','cross-tenant-negatives':'declared tenant/actor relation guards','create-relations-and-role-guard':'resource create, scoped relation and role conditions','partial-update-optimistic-lock':'declared transition patch, expect/version and owner policy','idempotent-replay-single-effect':'declarative state transition plus existing idempotent execution primitive','transitions-and-role-guards':'declared state and role composition','local-negative-control':'separate normalized-only control, no case-level native match'},
 'Community':{'draft-publish-hide-restore-lifecycle':'declared transitions/state and author/moderator access','comments-offset-aggregates-count-vs-sum':'declared relations, aggregation visibility and paging','views-counter-and-cursor-feed':'declared transition plus pagination, filter/sort policy','moderation-revokes-public-comment-paths-and-restores-visible-only':'declared parent-state and comment visibility','comments-relations-and-count':'declared relation traversal and count policy','draft-visibility-author-only':'declared draft/public actor row policy','views-counter-replay':'declared view transition and existing idempotency primitive','budget-and-cursor-guard-negatives':'declared cursor/read budget and scoped access','draft-to-published-bulk-transition':'declared bounded target transition','count-vs-sum-visibility-contract':'declared aggregate source visibility and count/sum release'},
 'Teamdocs':{'D1':'membership relation and actor-scoped organization policy','D2':'owner/admin policy and membership create/promote transitions','D3':'declared visibility and publish/unpublish state guards','D4':'organization-specific actor role predicates and owner policy','D5':'declared sharing, regrant/revoke and optimistic edit rules','D6':'declared field visibility and annotation policy','D7':'declared traversal and editor aggregate','D8':'membership departure and row/share predicates','D9':'organization membership removal with grant scoping','D10':'share downgrade and edit/read distinction'},
}
def classify_source(workload,row):
 # Source classification (not matched native-execution support verdict): bounded fixture combines
 # declared row/field access predicates, transitions, aggregate/cursor/budget/receipt behavior.
 # Primitive behavior may be L1, but highest necessary fixture-level declaration composition L2.
 if workload=='SaaS' and row['source']=='local-negative-control':
  return 'UNMATCHED_LOCAL_CONTROL'
 return 'L2_SOURCE_COMPOSITION_NOT_SAME_CASE_RUNTIME'
def native_summary(workload,document):
 if workload=='SaaS':
  require(document['status']=='PASS' and document['actual_cases']==len(document['scenarios'])==7,'bad native SaaS scenario receipt')
  return {'required_named_groups':7,'extra_records':[],'scope':'native original Python scenario groups; not normalized REST cases'}
 require(document['success'] is True and document['exitCode']==0,'native receipt not successful')
 required=[(u,n) for u,ns in document['requiredScenarios'].items() for n in ns]
 require(len(required)==({'Community':15,'Teamdocs':10})[workload],'changed native required scenario denominator')
 results=[(r['unit'],r['name']) for r in document['results']]
 require(all(r['status']=='PASS' for r in document['results'] if (r['unit'],r['name']) in required),'native required non-pass result')
 require([r for r in results if r in required]==required,'native required group missing, duplicated or reordered')
 ex=[r for r in results if r not in required]
 expected=[('community/ts','typescript-typecheck'),('community/ts','count-vs-sum')] if workload=='Community' else [('teamdocs/ts','typescript-typecheck')]
 require(ex==expected,'unexpected native extras')
 for r in document['results']:
  if (r['unit'],r['name']) in ex: require(r['status']==('INFO' if r['name']=='count-vs-sum' else 'PASS'),'unexpected native supplemental status')
 return {'required_named_groups':len(required),'extra_records':[{'unit':r['unit'],'name':r['name'],'status':r['status']} for r in document['results'] if (r['unit'],r['name']) in ex],'scope':'native canonical group receipts; Teamdocs corrected fixture now merged, not normalized REST per-case measurement'}
def dto_repeat(text,groups):
 # Count explicit repeated field declarations for known same-resource input DTO classes, not arbitrary name matches.
 tree=ast.parse(text)
 fields={n.name:{x.target.id for x in n.body if isinstance(x,ast.AnnAssign) and isinstance(x.target,ast.Name)} for n in tree.body if isinstance(n,ast.ClassDef)}
 result={}
 for label,names in groups.items():
  require(all(n in fields for n in names),'missing DTO declaration')
  c=Counter(x for n in names for x in fields[n]);result[label]={k:v-1 for k,v in sorted(c.items()) if v>1}
 return result,sum(sum(v.values()) for v in result.values())
def write_csv(path,rows,fieldnames):
 with open(path,'w',newline='') as f:
  w=csv.DictWriter(f,fieldnames=fieldnames);w.writeheader();w.writerows(rows)
def measure(root=ROOT):
 m=json.loads((root/'frozen-inputs.json').read_text())
 require(set(m['workloads'])==set(EXPECTED),'missing/extra workload')
 files=[];summaries=defaultdict(Counter);texts={};seen=set()
 for meta in m['files']:
  require(meta['path'] not in seen,'source file counted twice')
  seen.add(meta['path']);text=verify(meta,root);texts[meta['path']]=text
  c=line_counts(text,meta['ranges']);summaries[(meta['workload'],meta['framework'])].update(c)
  files.append({'path':meta['path'],'workload':meta['workload'],'framework':meta['framework'],'sha256':meta['sha256'],'nonblank_lines':sum(c.values()),**{r:c[r] for r in sorted(CATEGORIES)}})
 summary=[]
 for (w,f),c in sorted(summaries.items()):
  summary.append({'workload':w,'framework':f,'nonblank_source_inventory':sum(c.values()),'backend_app_slice_total':sum(c[r] for r in APP_CATEGORIES),**{r:c[r] for r in sorted(CATEGORIES)}})
 case_rows=[];log_rows=[];workload_results={}
 for workload,meta in m['workloads'].items():
  cases=json.loads(verify(meta,root))['cases'];ids=validate_cases(cases,workload)
  require(meta['expected_count']==EXPECTED[workload],'wrong fixed count pin')
  require(set(m['logs'][workload])==FRAMEWORKS,'missing/extra framework log')
  for framework,l in m['logs'][workload].items():
   verify(m['framework_receipts'][workload][framework],root)
   extras=m['allowed_log_extras'].get(workload,{}).get(framework,[])
   hits=validate_log(verify(l,root),ids,extras)
   log_rows.append({'workload':workload,'framework':framework,'matched_case_markers':hits,'excluded_extra_markers':';'.join(extras),'log_sha256':l['sha256']})
  classification=Counter()
  for c in cases:
   level=classify_source(workload,c);classification[level]+=1
   case_rows.append({'workload':workload,'case_id':c['id'],'source_group':c['source'],'request_actor':c['actor'],'method':c['method'],'path':c['path'],'expected_http':c['status'],'frameworks_with_prior_exact_case_receipt':4,'aip_source_level_label':level,'aip_source_reason':SOURCE_REASONS[workload][c['source']],'aip_native_same_case_result':'NOT_MEASURED'})
  ndoc=json.loads(verify(m['aip_native_evidence'][workload]['results'],root))
  verify(m['aip_native_evidence'][workload]['receipt'],root)
  workload_results[workload]={'normalized_business_case_count':len(ids),'frameworks_with_receipts':4,'prior_framework_case_assertions':4*len(ids),'aip_source_classifications':classification,'aip_original_native_summary':native_summary(workload,ndoc),'aip_same_normalized_cases_measured':None}
 dtos={}
 for workload,path,groups in [
  ('SaaS','inputs/g06/fastapi_baseline.py',{'Task':['TaskInput','EditInput']}),
  ('Community','inputs/g06/community/fastapi_community.py',{}),
  ('Teamdocs','inputs/g06/teamdocs/fastapi_teamdocs.py',{'Doc':['Draft','Edit','Annotate'],'Share':['ShareInput','GrantInput']})
 ]:
  details,n=dto_repeat(texts[path],groups);dtos[workload]={'FastAPI_explicit_repeat_field_declarations':n,'same_resource_input_classes_only':details,'other_framework_inline_dto_duplication':'NOT_SEPARABLY_MEASURED'}
 columns=['workload','framework','nonblank_source_inventory','backend_app_slice_total',*sorted(CATEGORIES)]
 write_csv(root/'source-role-summary.csv',summary,columns)
 write_csv(root/'source-file-inventory.csv',files,['path','workload','framework','sha256','nonblank_lines',*sorted(CATEGORIES)])
 write_csv(root/'normalized-case-crosswalk.csv',case_rows,list(case_rows[0]))
 write_csv(root/'prior-framework-marker-check.csv',log_rows,list(log_rows[0]))
 result={'basis':m['basis'],'latest_checked':m['latest_checked'],'distinct_normalized_cases':sum(EXPECTED.values()),'prior_framework_case_receipts_total':sum(r['matched_case_markers'] for r in log_rows),'new_framework_runs_here':0,'matched_aip_rest_cases':None,'normalized':workload_results,'dto_repeats':dtos,'runtime_topology':m['topology'],'source_inventory_files':len(files),'scope':'nonblank physical source lines incl comments; exact input files, not equivalent matched product LOC or author-effort measurement; mixed code separately; no ratio/time/token claim'}
 (root/'measurement.json').write_text(json.dumps(result,indent=2)+'\n')
 return result
if __name__=='__main__':
 r=measure();print(json.dumps({k:r[k] for k in ['distinct_normalized_cases','prior_framework_case_receipts_total','new_framework_runs_here','matched_aip_rest_cases','source_inventory_files']},indent=2))
