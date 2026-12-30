"""Trusted local application boundary with durable attempt journal; no actual financial integration."""
import os,json,time,sqlite3,urllib.request,urllib.error,http.client,http.server,sys,hmac
from pathlib import Path
from provider import pack,sign,REQ,RECEIPT
D=Path(__file__).parent
def journal():
 c=sqlite3.connect(D/'adapter.sqlite',timeout=8);c.execute('CREATE TABLE IF NOT EXISTS journal(identity TEXT PRIMARY KEY, body TEXT NOT NULL, state TEXT NOT NULL)');return c
def native(path,body,bearer=None):
 q=urllib.request.Request('http://'+os.environ['APP_NATIVE']+path,data=json.dumps(body).encode(),headers={'Content-Type':'application/json','X-AIP-Contract':os.environ['APP_FP'],'Authorization':bearer or 'Bearer '+os.environ['APP_GATEWAY']})
 try:r=urllib.request.urlopen(q,timeout=10)
 except urllib.error.HTTPError as ex:r=ex
 with r:o=json.loads(r.read());status=r.status
 print(json.dumps({'native':path,'body':body,'status':status,'result':o,'caller':bool(bearer)}),file=sys.stderr,flush=True);return status,o
def read(id,bearer):
 _,o=native('/read',{'query':{'read':'OrderUnit','select':['id','owner','qty','state','captureRef','refundRef','settleRef'],'filter':[{'field':'id','op':'eq','value':id}],'limit':1}},bearer)
 return o['rows'][0] if o.get('ok') and len(o.get('rows',[]))==1 else None
def provider(path,e):
 raw=pack(e);headers={'content-type':'application/json','X-Test-Request':sign(REQ,raw)};q=urllib.request.Request('http://'+os.environ['APP_PROVIDER']+path,data=raw,headers=headers)
 try:
  try:r=urllib.request.urlopen(q,timeout=3)
  except urllib.error.HTTPError as ex:r=ex
  with r:body=r.read();sig=r.headers.get('X-Test-Receipt','');status=r.status
  if not hmac.compare_digest(sig,sign(RECEIPT,body)):out={'status':'UNVERIFIED'}
  else:out=json.loads(body)
 except (urllib.error.URLError,http.client.RemoteDisconnected,TimeoutError,ConnectionError) as ex:out={'status':'TRANSPORT_UNKNOWN','exception':type(ex).__name__};sig='';status=0;body=b''
 print(json.dumps({'provider':path,'body':e,'requestSignature':headers['X-Test-Request'],'status':status,'responseRaw':body.decode(),'receiptSignature':sig,'result':out}),file=sys.stderr,flush=True);return out
class H(http.server.BaseHTTPRequestHandler):
 def reply(self,status,o):
  self.send_response(status);self.send_header('Content-Type','application/json');self.end_headers();self.wfile.write(json.dumps(o).encode())
 def do_POST(self):
  if self.path not in ('/attempt','/reconcile'):return self.reply(404,{'code':'NO_ROUTE'})
  n=int(self.headers.get('Content-Length','0'))
  if not 0<n<4096:return self.reply(400,{'code':'BAD_BODY'})
  b=json.loads(self.rfile.read(n));auth=self.headers.get('Authorization')
  if set(b)!={'order','kind'} or b['kind'] not in ('capture','refund','settle') or not isinstance(b['order'],str):return self.reply(400,{'code':'ONLY_ORDER_KIND'})
  if not auth:return self.reply(403,{'code':'NO_OWNER_AUTH'})
  o=read(b['order'],auth)
  if not o:return self.reply(403,{'code':'ORDER_NOT_VISIBLE'})
  kind=b['kind'];ref=o[{'capture':'captureRef','refund':'refundRef','settle':'settleRef'}[kind]];e={'identity':kind+'-'+str(ref),'order':o['id'],'subject':'fixture-owner-'+o['owner'],'kind':kind,'reference':ref,'units':o['qty']}
  ident=e['identity'];expected={'capture':'BOUND','refund':'CAPTURED','settle':'CAPTURED'}[kind]
  with journal() as c:
   c.execute('BEGIN IMMEDIATE');old=c.execute('SELECT body,state FROM journal WHERE identity=?',(ident,)).fetchone()
   if self.path=='/attempt':
    if old:return self.reply(409,{'code':'LOOKUP_REQUIRED'})
    if o['state']!=expected:return self.reply(409,{'code':'NATIVE_STATE_REFUSED'})
    c.execute('INSERT INTO journal VALUES(?,?,?)',(ident,pack(e).decode(),'ATTEMPTED'));c.commit()
   elif not old or json.loads(old[0])!=e:return self.reply(409,{'code':'NO_MATCHING_ATTEMPT'})
  receipt=provider('/attempt' if self.path=='/attempt' else '/status',e)
  if receipt.get('status')!='CONFIRMED':
   state='DECLINED' if receipt.get('status')=='DECLINED' else 'UNKNOWN'
   with journal() as c:c.execute('UPDATE journal SET state=? WHERE identity=?',(state,ident))
   return self.reply(200,{'code':state,'sent':self.path=='/attempt'})
  if any(receipt.get(k)!=val for k,val in e.items()):
   with journal() as c:c.execute('UPDATE journal SET state=? WHERE identity=?',('UNKNOWN',ident))
   return self.reply(409,{'code':'RECEIPT_MISMATCH'})
  status,r=native('/apply',{'key':'provider-'+ident,'request':{'apply':'OrderUnit.'+kind,'target':{'ids':[o['id']]},'input':{'reference':ref}}})
  if r.get('ok'):
   with journal() as c:c.execute('UPDATE journal SET state=? WHERE identity=?',('RECONCILED',ident))
  return self.reply(status,{'code':'NATIVE','result':r})
 def log_message(self,*a):pass
if __name__=='__main__':
 with journal():pass
 server=http.server.ThreadingHTTPServer(('127.0.0.1',0),H);print('127.0.0.1:'+str(server.server_port),flush=True);server.serve_forever()
