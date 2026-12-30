import json,hmac,hashlib,base64,re
from pathlib import Path
D=Path(__file__).parent;R=lambda f:json.loads((D/f).read_text());N=0
def ck(n,v):
 global N
 assert v,n
 N+=1;print('PASS',n)
vectors=R('hmac-vectors.json')
for i,v in enumerate(vectors):
 body,sig=v['token'].split('.');p=json.loads(base64.urlsafe_b64decode(body+'='*((4-len(body)%4)%4)))
 ck('decoded synthetic issued body '+str(i),p==v['parsed'])
 ck('independent Python guest HMAC '+str(i),p['g']==hmac.new(v['secret'].encode(),('guest\0'+v['guest']).encode(),hashlib.sha256).hexdigest())
 ck('independent Python signature '+str(i),sig==hmac.new(v['secret'].encode(),('ticket\0'+body).encode(),hashlib.sha256).hexdigest())
 ck('exact two-hour TTL nonce format '+str(i),p['exp']-p['iat']==7200000 and bool(re.fullmatch('[A-Za-z0-9_-]{24}',p['n'])))
ck('distinct nonce same guest',vectors[0]['parsed']['n']!=vectors[1]['parsed']['n'] and vectors[0]['parsed']['g']==vectors[1]['parsed']['g'])
expected={'2499':(429,'too-fast',0,0),'2500':(201,None,1,0),'replay':(200,None,1,0),'account change':(201,None,1,1),'auth rejection':(201,None,1,1),'foreign guest':(403,'ticket',0,0),'missing guest':(403,'ticket',0,0),'wrong slug':(403,'ticket',0,0),'bad HMAC':(403,'ticket',0,0),'expiry-1':(200,None,1,0),'expiry':(403,'ticket',0,0),'rotation':(403,'ticket',0,0),'share stopped replay':(200,None,1,0),'share stopped new':(404,'none',1,0),'delete then fresh':(201,None,1,0)}
traces=R('route-traces.json');ck('all intended route traces present',set(expected)=={x['label'] for x in traces})
for x in traces:ck(x['label']+' exact route/fixture effects',tuple(x[k] for k in ('status','code','repo','auth'))==expected[x['label']])
ck('verified fixture account not cookie claim',next(x for x in traces if x['label']=='account change')['viewer']=='fixture-verified-other')
ck('verified auth rejection viewer null',next(x for x in traces if x['label']=='auth rejection')['viewer'] is None)
for x in R('repo-mock-traces.json'):
 want=int(hmac.new(vectors[0]['secret'].encode(),('rarity\0'+x['nonce']).encode(),hashlib.sha256).hexdigest()[:8],16)/2**32
 ck('independent rarity HMAC '+x['nonce'],want==x['rarityRoll'])
checks=R('checks.json')
ck('all 48 actual checks passed',len(checks)==48 and all(x['pass'] for x in checks))
for name in ('reference same request key different nonce refuses','reference same request key different verified account refuses'):
 ck(name,next(x for x in checks if x['name']==name)['actual']=='reference-key-conflict')
print('INDEPENDENT',N,'/',N)
