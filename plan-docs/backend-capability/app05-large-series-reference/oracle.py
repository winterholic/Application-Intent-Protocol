# Reconstruct all 60,000 invented rows independently from deterministic seed formula.
import datetime as dt,decimal,json,hashlib
from pathlib import Path
D=Path(__file__).parent;R=lambda n:json.loads((D/n).read_text());N=0
def ck(n,v):
 global N
 assert v,n
 N+=1;print('PASS',n)
base=dt.date(2030,1,1);UTC=dt.timezone.utc;rows=[]
for g in range(1,60001):
 day=base+dt.timedelta(days=g%90);stamp=dt.datetime.combine(day,dt.time(),UTC)+dt.timedelta(minutes=(g//90)%60)
 rows.append({'id':str(g),'symbol':'FIXTURE-'+chr(65+g%5),'title':'Fixture Alpha literal %_ sample' if g%17==0 else 'Fixture Beta X sample','day':day.isoformat(),'observedAt':stamp.isoformat(),'value':format(decimal.Decimal(g%10000-5000)/100,'.2f')})
def owner(a):return [r for r in rows if (int(r['id'])<=45000 if a=='alpha' else int(r['id'])>45000)] if a else []
def filt(rs,fs):
 for f in fs or []:
  k,op,v=f['field'],f['op'],f['value']
  def match(r):
   a=r[k]
   if k=='observedAt':a=dt.datetime.fromisoformat(a);b=dt.datetime.fromisoformat(v.replace('Z','+00:00'))
   elif k=='value':a=decimal.Decimal(a);b=decimal.Decimal(v)
   else:b=v
   return a==b if op=='eq' else b in a if op=='contains' else a>=b if op=='gte' else a<=b
  rs=[r for r in rs if match(r)]
 return sorted(rs,key=lambda r:(r['observedAt'],int(r['id'])))
def normalize(rs):
 return [{**r,'observedAt':dt.datetime.fromisoformat(r['observedAt'].replace('Z','+00:00')).astimezone(UTC).isoformat(),'value':format(decimal.Decimal(r['value']),'.2f')} for r in rs]
pages=[json.loads(l) for l in (D/'pages.jsonl').read_text().splitlines()];pos=0
for s in R('scans.json'):
 expected=filt(owner(s['actor']),s['filters']);sqloracle=R('oracle-'+s['label']+'.json');ck(s['label']+' independent 60k formula exact SQL entire oracle',expected==sqloracle)
 actual=[];prev=None
 for i in range(s['pages']):
  x=pages[pos];pos+=1;q=x['query'];r=normalize(x['result']['rows'])
  ck(s['label']+' page '+str(i)+' exact wire contract/result/cursor',
    x['status']==200 and x['result']['ok'] and x['actor']==s['actor'] and q['limit']==s['size'] and q.get('after')==prev and r==expected[len(actual):len(actual)+s['size']])
  if r:prev={'observedAt':x['result']['rows'][-1]['observedAt'],'id':r[-1]['id']}
  actual+=r
 ck(s['label']+' exact all rows count and digest',len(actual)==len(expected)==s['count'] and hashlib.sha256(json.dumps(actual,separators=(',',':'),sort_keys=True).encode()).hexdigest()==s['digest'])
ck('all actual raw pages consumed',pos==len(pages)==208)
ck('complete synthetic owner partitions equal all 60000 IDs',set(x['id'] for x in owner('alpha'))|set(x['id'] for x in owner('beta'))=={str(i) for i in range(1,60001)})
for x in [json.loads(l) for l in (D/'reads.jsonl').read_text().splitlines()]:
 q=x['query'];r=x['result']
 if not r.get('ok'):
  ck('negative wire guard '+str(r.get('code')),r.get('code') is not None)
  continue
 if 'aggregate' in q:
  rs=filt(owner(x['actor']),q.get('filter'))
  expected=len(rs) if q['aggregate']=='Reading.count' else format(sum((decimal.Decimal(z['value']) for z in rs),decimal.Decimal('0')),'.2f')
  ck(str(x['actor'])+' independent aggregate '+q['aggregate'],r['rows']==[expected])
 else:ck('negative owner/anonymous row scope exact empty',r['rows']==[])
ck('actual 60k checksum exact stable',R('baseline.json')==R('final-state.json'))
ck('all 35 actual checks correct',len(R('checks.json'))==35 and all(x['pass'] for x in R('checks.json')))
print('INDEPENDENT',N,'/',N)
