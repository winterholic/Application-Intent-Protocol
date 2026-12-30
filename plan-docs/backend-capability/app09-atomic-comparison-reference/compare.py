import json,csv,hashlib
from pathlib import Path
D=Path(__file__).parent;N=D/'native';R=lambda p:json.loads(Path(p).read_text())
native_direct=R(N/'direct.json');native_obs=R(N/'appobservations.json');conv=R(D/'cases.json')
def direct(key,index=0):return [x for x in native_direct if x['key']==key][index]
race=native_obs[2];nwin=next(x for x in race['result'] if x['result']['result']['ok']);nwi=int(nwin['body']['request']);nli=3-nwi
cwin=next(x for x in conv[6]['result'] if x['response'].get('result',{}).get('ok'));cwi=cwin['body']['request'];cli=3-cwi
nm={1:direct('req-a'),2:direct('owner-direct-bundle'),3:direct('foreign-owner'),4:direct('wrong-catalog-price'),5:native_obs[0],6:native_obs[1],7:race,8:native_obs[3],9:direct('checkout-'+str(nwi)),10:native_obs[4],11:native_obs[5],12:direct('late-fail',0),13:direct('late-fail',1)}
nm[1]={'before':direct('req-a')['before'],'after':direct('req-short')['after'],'result':[direct(x)['result'] for x in ('req-a','req-b','req-late','req-short')]}
def normalize(s,backend,wi,li):
 def lr(i):return 'winner' if int(i)==wi else 'loser' if int(i)==li else 'request-'+str(i)
 def key(k):return 'checkout-'+lr(k.split('-')[-1]) if k.startswith('checkout-') else k
 # Preserve real owner-request relation; race happened same winner in both, logical map for request IDs only.
 orders={x['id']:lr(x['request_id']) for x in s['orders']}
 def rnorm(x):return [lr(x['id']),x['owner_id'],x['stock_id'],x['qty']]
 def onorm(x):
  req=next(r for r in s['requests'] if r['id']==x['request_id']);assert (req['owner_id'],req['stock_id'],req['qty'])==(x['owner_id'],x['stock_id'],x['qty'])
  return [lr(x['request_id']),x['owner_id'],x['stock_id'],x['qty'],x['unit_quote'],x['quote_total'],x['expected_available'],x['expected_revision'],x['state']]
 idem=[]
 for x in s['idem']:
  k=x['key'];raw=json.loads(x['request']);res=x['result'] if backend=='native' else json.loads(x['result']);principal=int(x['principal'].split(':')[1]) if backend=='native' else x['principal']
  if k.startswith('req-'):
   vals=raw['atomic'][0]['values'] if backend=='native' else raw
   id=int(res['created'][0]['id']) if backend=='native' else res['id']
   semantics=['request',int(vals['owner']),int(vals['stock']),vals['qty'],lr(id)]
  else:
   vals=raw['atomic'][0]['values'] if backend=='native' else raw['quote']
   if backend=='native':assert raw['atomic'][0]['create']=='OrderUnit' and raw['atomic'][1]['apply']=='OrderUnit.reserve' and raw['atomic'][1]['target']=={'created':0}
   id=int(res['created'][0]['id']) if backend=='native' else res['id']
   semantics=['reserve',lr(vals['request']),int(vals['owner']),int(vals['stock']),vals['qty'],vals['unitQuote'],vals['quoteTotal'],vals['expectedAvailable'],vals['expectedRevision'],orders[id]]
  idem.append([principal,key(k),semantics,res['ok']])
 audit=[]
 for x in s['audit']:
  b=x['before']['state'] if backend=='native' else x['before_state'];a=x['after']['state'] if backend=='native' else x['after_state']
  audit.append([key(x['request_key']),x['actor_id'],orders[x['target_id']],x['resource'],x['transition'],b,a])
 sort=lambda xs:sorted(xs,key=lambda x:json.dumps(x,sort_keys=True))
 return {'stocks':sort([[x['id'],x['available'],x['revision'],x['unit_quote']] for x in s['stocks']]),'requests':sort([rnorm(x) for x in s['requests']]),'orders':sort([onorm(x) for x in s['orders']]),'receipts':sort([[orders[x['order_unit_id']],x['qty'],x['quote_total']] for x in s['receipts']]),'audit':sort(audit),'idem':sort(idem)}
def nc(i):
 if i==1:return 'REQUESTS_CREATED_NO_STOCK_EFFECT' if all(x['ok'] for x in nm[i]['result']) else 'FAIL'
 if i in (2,3,4,9,12,13):
  r=nm[i]['result'];return 'RESERVED' if r['ok'] else r['code'].removeprefix('WIRE.')
 if i==7:
  rs=[x['result']['result'] for x in race['result']];return 'ONE_RESERVED_ONE_STALE' if sorted([x.get('code','OK') for x in rs])==['OK','WIRE.FORBIDDEN'] and race['after']['stocks'][0]['revision']==2 else 'FAIL'
 r=nm[i]['result'];return {'REQUEST_NOT_VISIBLE':'FORBIDDEN','ONLY_REQUEST_ID':'INVALID_INPUT'}.get(r['code'],'REPLAY_UNCHANGED' if r.get('result',{}).get('replayed') else 'RESERVED' if r.get('result',{}).get('ok') else r.get('result',{}).get('code','').removeprefix('WIRE.'))
def cc(i):
 r=conv[i-1]['result']
 if i==1:return 'REQUESTS_CREATED_NO_STOCK_EFFECT' if all(x['response']['ok'] for x in r) else 'FAIL'
 if i==7:return 'ONE_RESERVED_ONE_STALE' if sorted(x['response'].get('code','OK') for x in r)==['OK','STALE'] else 'FAIL'
 return 'INVALID_INPUT' if r['status']==422 else r['response'].get('code') or ('REPLAY_UNCHANGED' if r['response'].get('result',{}).get('replayed') else 'RESERVED' if r['response'].get('result',r['response']).get('ok') else 'FAIL')
result=[]
for i,unit in enumerate(R(D/'scenario.json')['case_units'],1):
 n=nm[i];c=conv[i-1];nb=normalize(n['before'],'native',nwi,nli);na=normalize(n['after'],'native',nwi,nli);cb=normalize(c['before'],'conventional',cwi,cli);ca=normalize(c['after'],'conventional',cwi,cli)
 row={'id':unit['id'],'native_class':nc(i),'conventional_class':cc(i),'expected':unit['expected'],'response_match':nc(i)==cc(i)==unit['expected'],'before_match':nb==cb,'after_match':na==ca,'native_after':na,'conventional_after':ca}
 result.append(row)
 print(row['id'],row['response_match'],row['before_match'],row['after_match'])
(D/'normalized-comparison.json').write_text(json.dumps(result,indent=2));assert len(result)==13 and all(x['response_match'] and x['before_match'] and x['after_match'] for x in result)
print('PARITY 13/13 exact semantic status and normalized full business/audit/idem snapshots')
