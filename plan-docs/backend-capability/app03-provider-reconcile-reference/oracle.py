import json,sqlite3,hmac,hashlib
from pathlib import Path
D=Path(__file__).parent;R=lambda n:json.loads((D/n).read_text());N=0
def ck(n,v):
 global N
 assert v,n
 N+=1;print('PASS',n)
p=R('provider-final.json');j=R('journal-final.json');f=R('final-state.json');obs=R('appobservations.json')
with sqlite3.connect(D/'provider.sqlite') as c:
 ck('provider effects exact durable SQLite dump',[list(x) for x in c.execute('SELECT identity,body FROM effects ORDER BY identity')]==p['effects'])
 ck('provider observations exact durable SQLite dump',[list(x) for x in c.execute('SELECT identity,action,result FROM observations ORDER BY n')]==p['observations'])
with sqlite3.connect(D/'adapter.sqlite') as c:ck('persistent adapter journal exact dump',[list(x) for x in c.execute('SELECT identity,body,state FROM journal ORDER BY identity')]==j)
expected={
'capture-101':[('attempt','DROP_AFTER_COMMIT'),('status','CONFIRMED'),('status','CONFIRMED')],
'refund-201':[('attempt','DROP_AFTER_COMMIT'),('status','CONFIRMED'),('status','CONFIRMED')],
'capture-102':[('attempt','DROP_AFTER_COMMIT'),('status','UNKNOWN'),('status','CONFIRMED')],
'settle-302':[('attempt','CONFIRMED')],
'capture-103':[('attempt','DECLINED')]}
for id,seq in expected.items():ck(id+' exact single attempt and explicit status history',[(x[1],x[2]) for x in p['observations'] if x[0]==id]==seq)
for o in obs:
 c=o['call'];code=c['result']['code'];b=o['before'];a=o['after'];id=c['kind']+'-'+str({'capture':100,'refund':200,'settle':300}[c['kind']]+c['order'])
 if code!='NATIVE':ck(id+' '+code+' exact native full unchanged',a==b)
 else:
  r=c['result']['result']
  if r.get('replayed'):ck(id+' native replay exact full unchanged',a==b)
  else:
   ck(id+' one actual ledger/audit/idem after confirmed effect',all(len(a[k])-len(b[k])==1 for k in ('ledger','audit','idem')))
   ck(id+' only authenticated exact provider effect precedes native mutation',any(x[0]==id and x[2]=='CONFIRMED' for x in o['provider_after']['observations']))
 if code in ('LOOKUP_REQUIRED','ORDER_NOT_VISIBLE'):ck(id+' no provider calls or effects',o['provider_before']==o['provider_after'])
for id,body in p['effects']:
 e=json.loads(body);kind={'capture':'CAPTURE','refund':'REFUND','settle':'SETTLEMENT'}[e['kind']]
 matching=[l for l in f['ledger'] if l['kind']==kind and l['reference']==e['reference'] and l['order_unit_id']==int(e['order'])]
 ck(id+' exact independently stored authorized effect native quantity/order/ref',len(matching)==1 and matching[0]['qty']==e['units'])
 ck(id+' one durable matching journal reconciliation',any(z[0]==id and z[2]=='RECONCILED' and json.loads(z[1])==e for z in j))
 ck(id+' native idempotency stable identity',sum(x['key']=='provider-'+id for x in f['idem'])==1)
for st in f['stocks']:
 ids={o['id'] for o in f['orders'] if o['stock_id']==st['id']};delta=sum(l['qty'] if l['kind']=='REFUND' else -l['qty'] if l['kind']=='CAPTURE' else 0 for l in f['ledger'] if l['order_unit_id'] in ids)
 ck('independent stock conservation '+str(st['id']),st['available']==10+delta)
logs=[]
for path in D.glob('adapter-*.jsonl'):logs.extend(json.loads(l) for l in path.read_text().splitlines())
for x in logs:
 if 'provider' not in x:continue
 raw=json.dumps(x['body'],sort_keys=True,separators=(',',':')).encode()
 ck(x['body']['identity']+' independent request HMAC',hmac.new(b'fixture-request-key-not-real-0000000001',raw,hashlib.sha256).hexdigest()==x['requestSignature'])
 if x['status']:
  ck(x['body']['identity']+' independent receipt HMAC',hmac.new(b'fixture-receipt-key-not-real-000000001',x['responseRaw'].encode(),hashlib.sha256).hexdigest()==x['receiptSignature'])
 else:ck(x['body']['identity']+' actual transport unknown no receipt bytes',x['result']['status']=='TRANSPORT_UNKNOWN' and not x['responseRaw'] and not x['receiptSignature'])
ck('exact final order states',[(o['id'],o['state']) for o in f['orders']]==[(1,'REFUNDED'),(2,'SETTLED'),(3,'BOUND')])
ck('all 62 actual live checks passed',len(R('checks.json'))==62 and all(x['pass'] for x in R('checks.json')))
print('INDEPENDENT',N,'/',N)
