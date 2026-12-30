"""Independent deterministic reconciliation of durable raw native receipts.
No network/DB calls, no replay of actual operations, no bearer/JWT access.
"""
import json,datetime
from pathlib import Path
D=Path(__file__).resolve().parent
http=[json.loads(x) for x in (D/'http.jsonl').read_text().splitlines()]
sql=[json.loads(x) for x in (D/'sql.jsonl').read_text().splitlines()]
final=json.loads((D/'final-state.json').read_text())
native=json.loads((D/'checks.json').read_text())
checks=[]
def ok(label,test):
    if not test:raise AssertionError(label)
    checks.append(label);print('PASS',label)
def date(s):
    return None if s is None else datetime.datetime.fromisoformat(s.replace('Z','+00:00')).astimezone(datetime.timezone.utc)
ok('actual native corpus all pass',len(native)==144 and all(x['pass'] for x in native))
denials={
 'wrong-promote':'WIRE.FORBIDDEN','foreign-demote':'WIRE.MISSING_TARGET','self-approve':'WIRE.FORBIDDEN',
 'old-pre-restart':'WIRE.FORBIDDEN','old-post-restart':'WIRE.FORBIDDEN','approve-11-fresh':'WIRE.INVALID_STATE',
 'old-removed':'WIRE.MISSING_TARGET','self-invite':'WIRE.MISSING_TARGET','wrong-accept':'WIRE.FORBIDDEN',
 'regrant-member-deny':'WIRE.FORBIDDEN'}
actual=[r for r in http if r['result'].get('ok') is False]
ok('no unaccounted native failure',len(actual)==len(denials) and {r['label'] for r in actual}==set(denials))
for r in actual:
    ok('exact raw denial '+r['label'],r['status']==200 and r['result']['code']==denials[r['label']])
# Native checks assert complete business/audit/idem equality for every denial and replay.
denied_names=[x['name'] for x in native if x['name'].endswith('exact full business/audit/idem unchanged')]
ok('all ten denials have full state oracle',len(denied_names)==10)
ok('native restart state unchanged asserted',any(x['name']=='all DB state preserved across restart' and x['pass'] for x in native))
ok('old pre/post restart via different actual service generations',next(r for r in actual if r['label']=='old-pre-restart')['service']==0 and next(r for r in actual if r['label']=='old-post-restart')['service']==1)
# Exact independent known role/operation/actor/target audit projection.
idnew=next(x['id'] for x in final['memberships'] if x['org_id']==10 and x['user_id']==2)
iid=final['invitations'][0]['id']
docs={x['id']:x for x in final['docs']}
def appr_after(id,by):return {'state':'APPROVED','reviewedBy':by,'reviewedAt':date(docs[id]['reviewed_at'])}
expected=[
 ('submit-11',1,'Doc','submit',11,{'state':'DRAFT'},{'state':'PENDING'}),
 ('demote-102',1,'Membership','demote',102,{'role':'ADMIN'},{'role':'MEMBER'}),
 ('promote-103',1,'Membership','promote',103,{'role':'MEMBER'},{'role':'ADMIN'}),
 ('approve-11',3,'Doc','approve',11,{'state':'PENDING','reviewedBy':None,'reviewedAt':None},appr_after(11,3)),
 ('submit-12',1,'Doc','submit',12,{'state':'DRAFT'},{'state':'PENDING'}),
 ('remove-102',1,'Membership','remove',102,{'id':102,'org':10,'user':2,'role':'MEMBER'},None),
 ('accept-regrant',2,'Invitation','accept',iid,{'state':'PENDING'},{'state':'ACCEPTED'}),
 ('promote-regrant',1,'Membership','promote',idnew,{'role':'MEMBER'},{'role':'ADMIN'}),
 ('approve-12',2,'Doc','approve',12,{'state':'PENDING','reviewedBy':None,'reviewedAt':None},appr_after(12,2))]
def norm(s):
    if s is not None and 'reviewedAt' in s:return dict(s,reviewedAt=date(s['reviewedAt']))
    return s
ok('exact audit count',len(final['audit'])==len(expected))
for a,e in zip(final['audit'],expected):
    k,actor,res,tr,target,before,after=e
    ok(k+' independent audit actor/resource/transition/target/via',(a['request_key'],a['actor_id'],a['resource'],a['transition'],a['target_id'],a['via'])==(k,actor,res,tr,target,'apply'))
    ok(k+' independent audit exact before/after',(norm(a['before']),norm(a['after']))==(before,after))
# Every durable successful key equals its real native success request/result/principal.
successful={r['label']:r for r in http if r['path']=='/apply' and r['result'].get('ok') and not r['result'].get('replayed')}
ok('exact 10 durable idem records',len(successful)==len(final['idem'])==10 and {x['key'] for x in final['idem']}==set(successful))
actorids={'ownerA':1,'old':2,'new':3,'ownerB':4}
for i in final['idem']:
    r=successful[i['key']]
    ok(i['key']+' exact idem request',json.loads(i['request'])==r['payload']['request'])
    ok(i['key']+' exact idem result',i['result']==r['result'])
    ok(i['key']+' exact idem actor binding',i['principal']==f"actor:{actorids[r['actor']]}:ids:decimal-string-v13")
replays=[r for r in http if r['result'].get('replayed')]
ok('literal replay corpus',len(replays)==7)
for r in replays:
    first=successful[r['label']]
    payload={k:v for k,v in r['result'].items() if k!='replayed'}
    ok(r['label']+' same request actor result replay',r['actor']==first['actor'] and r['payload']==first['payload'] and payload==first['result'])
ok('final memberships exact independent role tuples',sorted((r['org_id'],r['user_id'],r['role']) for r in final['memberships'])==[(10,1,'OWNER'),(10,2,'ADMIN'),(10,3,'ADMIN'),(20,2,'ADMIN'),(20,3,'MEMBER'),(20,4,'OWNER')])
ok('old membership erased new membership identity',idnew!=102 and not any(r['id']==102 for r in final['memberships']))
ok('final invitation exactly accepted MEMBER',final['invitations']==[{'id':iid,'org_id':10,'recipient_id':2,'role':'MEMBER','state':'ACCEPTED'}])
ok('final document exact org owner state reviewer',[(r['id'],r['org_id'],r['owner_id'],r['state'],r['reviewed_by_id']) for r in final['docs']]==[(11,10,1,'APPROVED',3),(12,10,1,'APPROVED',2),(21,20,4,'PENDING',None)])
ok('actual review timestamps before dueAt',all(date(docs[i]['reviewed_at'])<date(docs[i]['due_at']) for i in (11,12)))
ok('Beta pending has no reviewer/timestamp',docs[21]['reviewed_at'] is None and docs[21]['reviewed_by_id'] is None)
ok('only fixture SQL seed writes; all later independent SQL observations SELECT',sql[0]['q'].lstrip().startswith('INSERT INTO') and all(x['q'].lstrip().startswith('SELECT') for x in sql[1:]))
(D/'independent-checks.json').write_text(json.dumps({'count':len(checks),'checks':checks},indent=2))
print('SUMMARY',len(checks),'/',len(checks))
