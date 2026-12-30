"""Actual trusted external synthetic collector process, not managed worker or scheduler."""
import os,sys,json,sqlite3,urllib.request,urllib.error,time
from pathlib import Path
D=Path(__file__).parent;mode,period=sys.argv[1:];SOURCE='synthetic';SERIES='fixture';CAP=2
assert period=='2030-01-01'
def log(x):
 with (D/'collector-traces.jsonl').open('a') as f:f.write(json.dumps({'mode':mode,'pid':os.getpid(),**x})+'\n');f.flush()
def native(path,body):
 q=urllib.request.Request(os.environ['APP_HTTP']+path,data=json.dumps(body).encode(),headers={'Content-Type':'application/json','X-AIP-Contract':os.environ['APP_FP'],'Authorization':'Bearer '+os.environ['APP_TOKEN']})
 try:r=urllib.request.urlopen(q,timeout=5)
 except urllib.error.HTTPError as e:r=e
 with r:o=json.loads(r.read());status=r.status
 log({'path':path,'body':body,'status':status,'result':o});assert o.get('ok'),o;return o
def query(resource):
 return {'read':resource,'select':['source','series','period','rowCount'] if resource=='CollectionReceipt' else ['source','series','period','slot','reading'],'filter':[{'field':k,'op':'eq','value':v} for k,v in [('source',SOURCE),('series',SERIES),('period',period)]],'limit':8}
def read(resource):return native('/read',{'query':query(resource)})['rows']
def provider():
 with sqlite3.connect(D/'provider.sqlite',timeout=5) as db:
  db.execute('CREATE TABLE IF NOT EXISTS calls(period TEXT PRIMARY KEY,n INTEGER NOT NULL)')
  db.execute('BEGIN IMMEDIATE');row=db.execute('SELECT n FROM calls WHERE period=?',(period,)).fetchone();n=row[0] if row else 0
  if n>=CAP:log({'provider':'cost_refused','calls':n});return None
  n+=1;db.execute('INSERT INTO calls VALUES(?,?) ON CONFLICT(period) DO UPDATE SET n=excluded.n',(period,n))
 log({'provider':'attempt','calls':n,'period':period});return None if n==1 else [(1,12),(2,34),(3,56)]
receipt=read('CollectionReceipt')
if receipt:
 rows=read('Reading');assert len(receipt)==1 and receipt[0]['rowCount']==len(rows)==3
 assert [(r['slot'],r['reading']) for r in rows]==[(1,12),(2,34),(3,56)]
 log({'checkpoint':'skip_provider','count':len(rows)})
 print(json.dumps({'period':period,'rowCount':len(rows),'sum':sum(r['reading'] for r in rows)}),flush=True);sys.exit(0)
rows=provider()
if rows is None:sys.exit(75)
dims={'owner':'1','source':SOURCE,'series':SERIES,'period':period}
ops=[{'create':'Reading','values':{**dims,'slot':s,'reading':v}} for s,v in rows]+[{'create':'CollectionReceipt','values':{**dims,'rowCount':len(rows)}}]
r=native('/apply',{'key':'collect:'+SOURCE+':'+SERIES+':'+period,'request':{'atomic':ops}})
# Actual result committed by native; deliberately terminate before returning app completion to parent Store process.
if mode=='lost':
 log({'cut':'after_actual_http_bundle_before_app_ack','native_ok':r['ok']});os._exit(76)
print(json.dumps({'period':period,'rowCount':len(rows),'sum':sum(v for _,v in rows)}),flush=True)
