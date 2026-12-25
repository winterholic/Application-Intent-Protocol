import json,re,hashlib,hmac,base64
from pathlib import Path
D=Path(__file__).parent;R=lambda n:json.loads((D/n).read_text());N=0
def ck(name,v):
 global N
 assert v,name
 N+=1;print('PASS',name)
src=R('source-sql.json');lines=(D/'source/src/server/repo.ts').read_text().splitlines();tr=R('sql-traces.json');paths=R('paths.json');v=R('synthetic-vectors.json')
owner='11111111-1111-4111-8111-111111111111';other='22222222-2222-4222-8222-222222222222';uid='aaaaaaaa-0000-4000-8000-000000000001';slug='fixtureSlug001'
nonces={x['t']['n'] for x in v['tokens']};hash_=hmac.new(v['secret'].encode(),('guest\0'+v['guest']).encode(),hashlib.sha256).hexdigest()
for t in v['tokens']:
 body,sig=t['token'].split('.');p=json.loads(base64.urlsafe_b64decode(body+'='*((4-len(body)%4)%4)));ck('exact original minted token HMAC '+p['n'],hmac.new(v['secret'].encode(),('ticket\0'+body).encode(),hashlib.sha256).hexdigest()==sig and p==t['t'] and p['s']==slug and p['g']==hash_ and p['exp']-p['iat']==7200000)
for name,s in src.items():
 lo,hi=s['lines'];raw='\n'.join(lines[lo-1:hi]).split('`')[1];ck(name+' exact tagged SQL source text',raw==s['original'])
 rebuilt=raw
 for i,b in enumerate(s['binds'],1):rebuilt=rebuilt.replace('${'+b+'}','$'+str(i),1)
 ck(name+' exact order and placeholders',rebuilt==s['sql'] and '${' not in rebuilt)
for t in tr:
 n=t['name']
 if n not in src:continue
 p=t['params'];ck(n+' PQexecParams exact pinned text/arity/actual success',t['sql']==src[n]['sql'] and len(p)==len(src[n]['binds']) and t['status'] in (1,2))
 if n=='first_replay':ck(n+' nonce/slug binds',p[0] in nonces and p[1]==slug)
 elif n=='share_lock':ck(n+' slug bind',p==[slug])
 elif n=='second_replay':ck(n+' nonce/universe binds',p[0] in nonces and p[1]==uid)
 elif n in ('count_guest','already_counted'):ck(n+' universe and independent HMAC guest binds',p==[uid,hash_])
 elif n=='insert_visit':
  last=next(x for x in reversed(tr) if x['name']=='new_uuid' and x['conn']==t['conn'] and x['end_ns']<t['start_ns'])
  ck(n+' exact database-generated UUID and synthetic domain binds',p[0]==last['rows'][0]['id'] and p[1:14]==[uid,None,True,'{}',57,'fixture-ornament','fixture','fixture result','[]',1,'visible',False,hash_] and p[14] in nonces and p[15:]==['common',11,True,False])
 elif n=='refresh_totals':ck(n+' all repeated universe binds exact',p==[uid]*3)
 elif n in ('refresh_read','inc_count','dec_count','replay_result_rows'):ck(n+' exact universe bind',p==[uid])
 elif n=='share':ck(n+' owner+season exact',p[1:]==[owner,2026] and type(p[0]) is bool)
 elif n=='lock_owned':ck(n+' actual owner/foreign bind',p[1] in (owner,other))
ck('all 16 source statements actual executed',set(src)=={t['name'] for t in tr if t['name'] in src})
first=[x for x in tr if x['name']=='first_replay' and x['conn'].startswith('fixture-race')]
locks=[x for x in tr if x['name']=='share_lock' and x['conn'].startswith('fixture-race')]
ck('both first replays before lock and empty',len(first)==2 and all(not x['rows'] for x in first) and max(x['end_ns'] for x in first)<=min(x['start_ns'] for x in locks))
ck('real lock wait and overlapping share lock calls',max(x['start_ns'] for x in locks)<min(x['end_ns'] for x in locks) and any(x['wait_event_type']=='Lock' for x in R('lock-observations.json')))
ck('actual original race path one ok one post-lock replay',len([x for x in paths if x['conn'].startswith('fixture-race') and x['kind']=='ok'])==1 and len([x for x in paths if x['conn'].startswith('fixture-race') and x.get('stage')=='second'])==1)
base,after,deleted,final=[R(x+'.json') for x in ('baseline','race-state','deleted-state','final-state')]
for label,s in [('initial',base),('race',after),('deleted',deleted),('final',final)]:
 u=next(x for x in s['universe'] if x['id']==uid);rows=[x for x in s['visits'] if x['universe_id']==uid]
 ck(label+' independent physical row + visible + counted gift sum',u['visit_count']==len(rows) and u['gift_count']==sum(x['status']=='visible' for x in rows) and u['gift_total']==sum(x['gift_score'] for x in rows if x['status']=='visible' and x['counted']))
ck('physical deletion frees nonce and valid same nonce gets new ID',len(after['visits'])==len(final['visits'])==1 and not deleted['visits'] and after['visits'][0]['ticket_nonce']==final['visits'][0]['ticket_nonce'] and after['visits'][0]['id']!=final['visits'][0]['id'])
ck('only expected source SQL action sequence',[(x['kind'],x.get('stage')) for x in paths if x['conn']=='fixture-oracle']==[('replayed','first'),('not-found',None),('not-found',None),('ok',None)])
ck('all 28 actual checks pass',len(R('checks.json'))==28 and all(x['pass'] for x in R('checks.json')))
print('INDEPENDENT',N,'/',N)
