import json
from pathlib import Path
D=Path(__file__).parent;R=lambda n:json.loads((D/n).read_text());N=0
def ck(n,v):
 global N
 assert v,n
 N+=1;print('PASS',n)
def bus(s):
 return {'stock':[(x['id'],x['available'],x['revision'],x['unit_quote']) for x in s['stocks']],
 'orders':[(x['id'],x['request_id'],x['owner_id'],x['stock_id'],x['qty'],x['unit_quote'],x['quote_total'],x['expected_available'],x['expected_revision'],x['state']) for x in s['orders']],
 'receipts':sorted((x['order_unit_id'],x['qty'],x['quote_total']) for x in s['receipts'])}
def reserve(b,vals,out):
 wanted=bus(b);sid=int(vals['stock']);rid=int(vals['request']);owner=int(vals['owner']);qty=vals['qty']
 req=next(x for x in b['requests'] if x['id']==rid);stock=next(x for x in b['stocks'] if x['id']==sid)
 assert [req['owner_id'],req['stock_id'],req['qty']]==[owner,sid,qty]
 assert [vals['expectedAvailable'],vals['expectedRevision'],vals['unitQuote'],vals['quoteTotal']]==[stock['available'],stock['revision'],stock['unit_quote'],qty*stock['unit_quote']]
 assert qty<=stock['available']
 oid=int(out['created'][0]['id'])
 wanted['stock']=[(i,a-qty if i==sid else a,r+1 if i==sid else r,p) for i,a,r,p in wanted['stock']]
 wanted['orders'].append((oid,rid,owner,sid,qty,vals['unitQuote'],vals['quoteTotal'],vals['expectedAvailable'],vals['expectedRevision'],'RESERVED'))
 wanted['receipts']=sorted(wanted['receipts']+[(oid,qty,vals['quoteTotal'])])
 return wanted
direct=R('direct.json')
for x in direct:
 if not x['result']['ok']:ck(x['key']+' exact whole DB unchanged',x['before']==x['after'])
 elif x['key']=='late-fail':
  ck('corrected late control independent business exact',reserve(x['before'],x['request']['atomic'][0]['values'],x['result'])==bus(x['after']))
  ck('corrected control exactly one audit/receipt/idem',all(len(x['after'][k])-len(x['before'][k])==1 for k in ['audit','receipts','idem']))
 else:
  ck(x['key']+' request-only no order/stock effect',bus(x['before'])==bus(x['after']))
late=[x for x in direct if x['key']=='late-fail'];ck('failed late exact valid bundle prefix + repeated terminal reserve',len(late)==2 and late[0]['request']['atomic'][:2]==late[1]['request']['atomic'] and late[0]['request']['atomic'][2]==late[1]['request']['atomic'][1] and late[0]['result']['code']=='WIRE.INVALID_STATE' and late[1]['result']['ok'])
for o in R('appobservations.json'):
 before=o['before'];after=o['after'];r=o['result']
 if o['request']=='race':
  xs=r;w=next(x for x in xs if x['result']['result']['ok']);l=next(x for x in xs if not x['result']['result']['ok'])
  ck('cross-instance actual overlapping native-backed calls',len({x['instance'] for x in xs})==2 and max(x['start_ns'] for x in xs)<min(x['end_ns'] for x in xs))
  ck('both quote same live revision/stock and both initially fit',all(x['result']['quoted']['expectedRevision']==1 and x['result']['quoted']['expectedAvailable']==10 and x['result']['quoted']['qty']==4 for x in xs))
  ck('race winner independent exact business rows',reserve(before,w['result']['quoted'],w['result']['result'])==bus(after))
  ck('one audit/receipt/order/idem committed',all(len(after[k])-len(before[k])==1 for k in ['audit','receipts','orders','idem']))
  ck('loser stale create refusal not stock shortage',l['result']['result']['code']=='WIRE.FORBIDDEN' and after['stocks'][0]['available']==6)
 elif r.get('result',{}).get('ok'):
  if r['result'].get('replayed'):ck('stable replay whole unchanged',before==after)
  else:ck(o['request']+' fresh requote independent exact reservation',reserve(before,r['quoted'],r['result'])==bus(after))
 else:ck(o['request']+' rejection full unchanged',before==after)
logs=[]
for i in range(2):logs.extend(json.loads(l) for l in (D/f'adapter{i}.jsonl').read_text().splitlines())
for x in logs:
 if x['native']!='/apply':continue
 vals=x['body']['request']['atomic'][0]['values']
 owner_reads=[r for r in logs if r['native']=='/read' and r['caller'] and r['body']['query']['read']=='CheckoutRequest' and any(y['id']==vals['request'] and y['owner']==vals['owner'] and y['stock']==vals['stock'] and y['qty']==vals['qty'] for y in r['result'].get('rows',[]))]
 stock_reads=[r for r in logs if r['native']=='/read' and not r['caller'] and r['body']['query']['read']=='Stock' and any(y['id']==vals['stock'] and y['unitQuote']==vals['unitQuote'] and y['available']==vals['expectedAvailable'] and y['revision']==vals['expectedRevision'] for y in r['result'].get('rows',[]))]
 ck('actual native caller request and catalog provenance '+vals['request'],bool(owner_reads and stock_reads) and vals['quoteTotal']==vals['unitQuote']*vals['qty'])
end=R('final-state.json')
ck('exact three reserved native orders and unique markers',len(end['orders'])==len(end['receipts'])==len({x['request_id'] for x in end['orders']})==3)
for o in end['orders']:
 r=next(x for x in end['receipts'] if x['order_unit_id']==o['id']);a=next(x for x in end['audit'] if x['target_id']==o['id']);ck('reservation receipt and audit bound '+str(o['id']),[r['qty'],r['quote_total'],a['after']['state']]==[o['qty'],o['quote_total'],'RESERVED'])
for stock in end['stocks']:
 ids={o['id'] for o in end['orders'] if o['stock_id']==stock['id']};debits=[r for r in end['receipts'] if r['order_unit_id'] in ids]
 ck('stock and revision conservation '+str(stock['id']),[stock['available'],stock['revision']]==[10-sum(r['qty'] for r in debits),1+len(debits)])
ck('all 45 checks pass',len(R('checks.json'))==45 and all(x['pass'] for x in R('checks.json')))
print('INDEPENDENT',N,'/',N)
