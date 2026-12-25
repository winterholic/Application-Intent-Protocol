import json,sqlite3,datetime
from pathlib import Path
D=Path(__file__).parent;R=lambda n:json.loads((D/n).read_text());N=0
def ck(n,v):
 global N
 assert v,n
 N+=1;print('PASS',n)
s=R('phase-snapshots.json');ck('four independent phases exact order',[x['phase'] for x in s]==['init','first','lost','recover'])
ck('exact persisted one stable job each phase',all(len(x['snapshot']['jobs'])==1 for x in s) and len({x['snapshot']['jobs'][0]['id'] for x in s})==1)
expected=[('QUEUED',0,0,0,0,0),('QUEUED',1,1,0,0,1),('RUNNING',2,2,3,1,2),('SUCCEEDED',3,3,3,1,2)]
for x,e in zip(s,expected):
 b=x['snapshot'];j=b['jobs'][0];ck(x['phase']+' exact independent state/attempt/epoch and data/provider',[j['state'],j['attempt'],j['lease_epoch'],len(b['readings']),len(b['receipts']),x['provider_calls']]==list(e))
 ck(x['phase']+' exact stable period schedule key and input',j['idempotency_key']=='schedule:synthetic:fixture:2030-01-01' and j['input']=={'period':'2030-01-01','series':'fixture','source':'synthetic'})
obs=[]
for phase in ['init','first','lost','recover']:
 text=(D/f'phase-{phase}.log').read_text().splitlines();obs.extend(json.loads(l[4:]) for l in text if l.startswith('OBS '))
ck('four actual independent Rust process IDs',len({x['pid'] for x in obs})==4)
by={x['phase']:x['row'] for x in obs}
dt=lambda f:datetime.datetime.fromisoformat(f)
ck('first retry exact accepted future next_run_at',dt(by['retry-queued']['next_run_at'])>dt(by['enqueued']['next_run_at']))
ck('second claim real backoff elapsed',dt(by['claimed-lost']['attempt_deadline'])-datetime.timedelta(seconds=4)>=dt(by['retry-queued']['next_run_at']))
ck('third claim actual real previous lease expired',dt(by['claimed-recover']['attempt_deadline'])-datetime.timedelta(seconds=4)>dt(by['lost-before-finish']['lease_until']))
ck('unconfirmed app ack leaves actual Store RUNNING no output',by['lost-before-finish']['state']=='RUNNING' and by['lost-before-finish']['output'] is None)
ck('settled actual output/cleared lease',by['settled']['output']=={'period':'2030-01-01','rowCount':3,'sum':102} and by['settled']['lease_owner'] is None)
tr=[json.loads(l) for l in (D/'collector-traces.jsonl').read_text().splitlines()];ck('three actual independent collector process IDs',len({x['pid'] for x in tr})==3)
ck('actual provider attempts exact order',[x['calls'] for x in tr if x.get('provider')=='attempt']==[1,2])
with sqlite3.connect(D/'provider.sqlite') as c:ck('durable provider calls bounded exact cap',c.execute('SELECT period,n FROM calls').fetchall()==[('2030-01-01',2)])
ck('first actual process no native effect',all(x.get('path')!='/apply' for x in tr if x['mode']=='first'))
effect=[x for x in tr if x.get('path')=='/apply'];ck('only one actual native atomic bundle and stable key',len(effect)==1 and effect[0]['body']['key']=='collect:synthetic:fixture:2030-01-01' and effect[0]['result']['ok'])
ck('exact bundle three readings and one receipt', [x['create'] for x in effect[0]['body']['request']['atomic']]==['Reading']*3+['CollectionReceipt'])
ck('actual collector before app ack cut with no stdout',(D/'collector-lost.stdout').read_bytes()==b'' and any(x.get('cut')=='after_actual_http_bundle_before_app_ack' for x in tr))
ck('actual recover process receipt read + rows and no provider',[(x.get('path'),x.get('checkpoint')) for x in tr if x['mode']=='recover']==[('/read',None),('/read',None),(None,'skip_provider')])
lost=s[2]['snapshot'];final=s[3]['snapshot']
ck('native committed data exact unchanged after recovery',all(lost[k]==final[k] for k in ['readings','receipts','idem']))
ck('final rows exact count sum independent',[(r['slot'],r['reading']) for r in final['readings']]==[(1,12),(2,34),(3,56)] and sum(r['reading'] for r in final['readings'])==102)
ck('one checkpoint owner/period and idem exact stable key',len(final['receipts'])==len(final['idem'])==1 and final['receipts'][0]['row_count']==3 and final['receipts'][0]['owner_id']==1 and final['idem'][0]['key']=='collect:synthetic:fixture:2030-01-01')
ck('all 21 direct Rust Store checks passed',sum(sum(l.startswith('PASS ') for l in (D/f'phase-{p}.log').read_text().splitlines()) for p in ['init','first','lost','recover'])==21)
ck('all 27 native observer checks passed',len(R('checks.json'))==27 and all(x['pass'] for x in R('checks.json')))
print('INDEPENDENT',N,'/',N)
