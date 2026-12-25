import sqlite3,os,json,time,subprocess,socket,urllib.request,urllib.error,threading,concurrent.futures
from pathlib import Path
D=Path(__file__).parent;os.environ['FIXTURE_DB']=str(D/'conventional.sqlite');os.environ['FIXTURE_BARRIER_DIR']=str(D)
assert os.statvfs(D).f_bavail*os.statvfs(D).f_frsize>=1610612736
assert os.statvfs('/tmp').f_bavail*os.statvfs('/tmp').f_frsize>=2147483648
subprocess.run(['python3','-B','seed.py'],check=True,cwd=D)
N=[];checks=[];cases=[];ps=[];ports=[]
def snap():
 with sqlite3.connect(D/'conventional.sqlite') as c:
  c.row_factory=sqlite3.Row
  return {k:[dict(x) for x in c.execute('SELECT * FROM '+table+' ORDER BY '+('principal,key' if k=='idem' else 'id'))] for k,table in [('stocks','stock'),('requests','request_unit'),('orders','order_unit'),('receipts','reservation_receipt'),('audit','audit'),('idem','idem')]}
def ck(n,a,b):
 p=a==b;checks.append({'name':n,'actual':a,'expected':b,'pass':p});print('PASS' if p else 'FAIL',n,'' if p else repr(a),flush=True)
def request(i,path,actor,body,key=None):
 headers={'Content-Type':'application/json','Authorization':'Bearer fixture-'+actor}
 if key:headers['Idempotency-Key']=key
 q=urllib.request.Request('http://127.0.0.1:'+str(ports[i])+path,data=json.dumps(body).encode(),headers=headers);t=time.monotonic_ns()
 try:r=urllib.request.urlopen(q,timeout=10)
 except urllib.error.HTTPError as e:r=e
 with r:o=json.loads(r.read());status=r.status
 item={'instance':i,'path':path,'actor':actor,'key':key,'body':body,'status':status,'response':o,'start_ns':t,'end_ns':time.monotonic_ns()};N.append(item);return item
def case(id,fn,expected,unchanged=False):
 b=snap();res=fn();a=snap();cases.append({'id':id,'before':b,'after':a,'result':res,'expected':expected})
 if unchanged:ck(id+' exact full DB unchanged',a,b)
 return res,a
def code(r):
 return 'INVALID_INPUT' if r['status']==422 else r['response'].get('code') or ('RESERVED' if r['response'].get('result',r['response']).get('ok') else 'UNKNOWN')
def vals(id,owner,stock,qty,price,avail,rev):return {'request':id,'owner':owner,'stock':stock,'qty':qty,'unitQuote':price,'quoteTotal':qty*price,'expectedAvailable':avail,'expectedRevision':rev}
def gateway(i,actor,key,quote,late=False):return request(i,'/fixture/gateway/bundle',actor,{'key':key,'quote':quote,'late':late})
try:
 for i in range(2):
  sock=socket.socket();sock.bind(('127.0.0.1',0));port=sock.getsockname()[1];sock.close();ports.append(port)
  p=subprocess.Popen(['python3','-B','-m','uvicorn','app:app','--host','127.0.0.1','--port',str(port),'--log-level','warning'],cwd=D,stdout=(D/f'uvicorn-{i}.log').open('w'),stderr=subprocess.STDOUT,env=os.environ);ps.append(p)
  start=time.monotonic()
  while True:
   assert p.poll() is None and time.monotonic()-start<10
   try:
    with urllib.request.urlopen(f'http://127.0.0.1:{port}/openapi.json',timeout=.2) as r:
     if r.status==200:break
   except Exception:time.sleep(.05)
 baseline=snap();(D/'baseline.json').write_text(json.dumps(baseline,indent=2))
 def mk():
  return [request(i%2,'/request',actor,{'owner':owner,'stock':st,'qty':qty},key) for i,(actor,owner,st,qty,key) in enumerate([('owner',1,1,4,'req-a'),('other',2,1,4,'req-b'),('owner',1,2,3,'req-late'),('owner',1,1,3,'req-short')])]
 r,s=case('01-owner-requests',mk,'REQUESTS_CREATED_NO_STOCK_EFFECT');ck('four authenticated owner requests created',[x['response']['id'] for x in r],[1,2,3,4]);ck('no order or stock effects',[s['stocks'],s['orders'],s['receipts']],[baseline['stocks'],[],[]])
 va=vals(1,1,1,4,7,10,1);vb=vals(2,2,1,4,7,10,1)
 for id,fn in [
 ('02-direct-owner',lambda:gateway(0,'owner','owner-direct-bundle',va)),
 ('03-foreign-owner',lambda:gateway(0,'gateway','foreign-owner',{**va,'owner':2})),
 ('04-wrong-price',lambda:gateway(1,'gateway','wrong-catalog-price',{**va,'unitQuote':1})),
 ('05-foreign-checkout',lambda:request(0,'/checkout','other',{'request':1}))]:
  r,s=case(id,fn,'FORBIDDEN',True);ck(id+' class',code(r),'FORBIDDEN')
 r,s=case('06-caller-quote',lambda:request(1,'/checkout','owner',{'request':1,'quoteTotal':1}),'INVALID_INPUT',True);ck('caller quote refusal class',code(r),'INVALID_INPUT')
 def race():
  (D/'race-enable').write_text('on')
  with concurrent.futures.ThreadPoolExecutor(max_workers=2) as pool:
   fs=[pool.submit(request,0,'/checkout','owner',{'request':1}),pool.submit(request,1,'/checkout','other',{'request':2})]
   start=time.monotonic()
   while not all((D/f'ready-{i}').exists() for i in (1,2)):
    assert time.monotonic()-start<5;time.sleep(.01)
   q=[json.loads((D/f'ready-{i}').read_text()) for i in (1,2)];ck('actual two independent same quote snapshot',[(x['expectedAvailable'],x['expectedRevision'],x['quoteTotal']) for x in q],[(10,1,28),(10,1,28)])
   (D/'race-go').write_text('go');xs=[f.result(timeout=10) for f in fs]
  (D/'race-enable').unlink();return xs
 r,s=case('07-stale-race',race,'ONE_RESERVED_ONE_STALE')
 ck('actual overlap two loopback processes',max(x['start_ns'] for x in r)<min(x['end_ns'] for x in r),True);ck('one success one stale',sorted(code(x) for x in r),['RESERVED','STALE']);ck('one reserved stock6 revision2',[s['stocks'][0]['available'],s['stocks'][0]['revision'],len(s['orders']),len(s['receipts']),len(s['audit'])],[6,2,1,1,1])
 winner=next(x for x in r if code(x)=='RESERVED');loser=next(x for x in r if code(x)=='STALE')
 wi=winner['body']['request'];li=loser['body']['request']
 r,s=case('08-stable-replay',lambda:request(1,'/checkout',winner['actor'],{'request':wi}),'REPLAY_UNCHANGED',True);ck('same key replay exact',r['response']['result'].get('replayed'),True)
 r,s=case('09-key-mismatch',lambda:gateway(0,'gateway','checkout-'+str(wi),{**winner['response']['quoted'],'quoteTotal':1}),'IDEMPOTENCY_MISMATCH',True);ck('same key changed payload class',code(r),'IDEMPOTENCY_MISMATCH')
 r,s=case('10-requote-loser',lambda:request(0,'/checkout',loser['actor'],{'request':li}),'RESERVED');ck('fresh revision2 and stock6 then debit stock2',[code(r),r['response']['quoted']['expectedRevision'],r['response']['quoted']['expectedAvailable'],s['stocks'][0]['available'],s['stocks'][0]['revision']],['RESERVED',2,6,2,3])
 r,s=case('11-insufficient',lambda:request(1,'/checkout','owner',{'request':4}),'INVALID_STATE',True);ck('insufficient refused',code(r),'INVALID_STATE')
 vl=vals(3,1,2,3,11,10,1)
 r,s=case('12-late-rollback',lambda:gateway(1,'gateway','late-fail',vl,True),'INVALID_STATE',True);ck('late rollback refused class',code(r),'INVALID_STATE')
 r,s=case('13-corrected-key',lambda:gateway(0,'gateway','late-fail',vl),'RESERVED');ck('same failed key now success exact stock',[code(r),s['stocks'][1]['available'],s['stocks'][1]['revision']],['RESERVED',7,2])
 final=snap();(D/'final-state.json').write_text(json.dumps(final,indent=2));ck('three reserved orders receipts and audit',[len(final[k]) for k in ['orders','receipts','audit','idem']],[3,3,3,7]);ck('fixed denominator',[x['id'] for x in cases],[x['id'] for x in json.load(open('scenario.json'))['case_units']])
finally:
 for p in ps:p.terminate();p.wait(timeout=10)
 for n,v in [('checks',checks),('wire',N),('cases',cases)]: (D/(n+'.json')).write_text(json.dumps(v,indent=2))
 print('SUMMARY',sum(x['pass'] for x in checks),'/',len(checks),'cases',len(cases),'http',len(N))
assert all(x['pass'] for x in checks)
