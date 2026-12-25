"""Private synthetic trusted quote + atomic native reservation adapter; not product/worker."""
import os,json,time,http.server,urllib.request,urllib.error,sys
from pathlib import Path
D=Path(__file__).parent
def native(path,body,bearer=None):
 q=urllib.request.Request('http://'+os.environ['APP_NATIVE']+path,data=json.dumps(body).encode(),headers={'Content-Type':'application/json','X-AIP-Contract':os.environ['APP_FP'],'Authorization':bearer or 'Bearer '+os.environ['APP_GATEWAY']})
 try:r=urllib.request.urlopen(q,timeout=10)
 except urllib.error.HTTPError as ex:r=ex
 with r:o=json.loads(r.read());status=r.status
 print(json.dumps({'native':path,'body':body,'status':status,'result':o,'caller':bool(bearer)}),file=sys.stderr,flush=True);return status,o
def read(resource,field,value,select,bearer=None):
 _,r=native('/read',{'query':{'read':resource,'select':select,'filter':[{'field':field,'op':'eq','value':value}],'limit':1}},bearer)
 return r['rows'][0] if r.get('ok') and len(r.get('rows',[]))==1 else None
FIELDS=['request','owner','stock','qty','unitQuote','quoteTotal','expectedAvailable','expectedRevision']
def bundle(vals):
 return {'atomic':[{'create':'OrderUnit','values':{**vals,'state':'PENDING'}},{'apply':'OrderUnit.reserve','target':{'created':0}}]}
class H(http.server.BaseHTTPRequestHandler):
 def reply(self,status,out):
  self.send_response(status);self.send_header('Content-Type','application/json');self.end_headers();self.wfile.write(json.dumps(out).encode())
 def do_POST(self):
  if self.path!='/checkout':return self.reply(404,{'code':'NO_ROUTE'})
  n=int(self.headers.get('Content-Length','0'))
  if not 0<n<4096:return self.reply(400,{'code':'BAD_BODY'})
  b=json.loads(self.rfile.read(n));bearer=self.headers.get('Authorization')
  if not isinstance(b,dict) or set(b)!={'request'} or not isinstance(b['request'],str) or not b['request'].isdigit():return self.reply(400,{'code':'ONLY_REQUEST_ID'})
  if not bearer:return self.reply(403,{'code':'NO_AUTH'})
  req=read('CheckoutRequest','id',b['request'],['id','owner','stock','qty'],bearer)
  if not req:return self.reply(403,{'code':'REQUEST_NOT_VISIBLE'})
  existing=read('OrderUnit','request',req['id'],['id','state']+FIELDS)
  if existing:
   vals={k:existing[k] for k in FIELDS}
  else:
   stock=read('Stock','id',req['stock'],['id','available','revision','unitQuote'])
   if not stock:return self.reply(404,{'code':'NO_STOCK'})
   vals={'request':req['id'],'owner':req['owner'],'stock':req['stock'],'qty':req['qty'],'unitQuote':stock['unitQuote'],'quoteTotal':stock['unitQuote']*req['qty'],'expectedAvailable':stock['available'],'expectedRevision':stock['revision']}
   # Explicit test-only synchronization files, no auth or stock overrides.
   if (D/'race-enable').exists():
    (D/f"quote-ready-{req['id']}").write_text(json.dumps(vals));start=time.monotonic()
    while not (D/'race-go').exists():
     if time.monotonic()-start>5:return self.reply(504,{'code':'TEST_BARRIER_TIMEOUT'})
     time.sleep(.01)
  status,r=native('/apply',{'key':'checkout-'+req['id'],'request':bundle(vals)})
  return self.reply(status,{'code':'NATIVE','result':r,'quoted':vals})
 def log_message(self,*a):pass
if __name__=='__main__':
 server=http.server.ThreadingHTTPServer(('127.0.0.1',0),H);print('127.0.0.1:'+str(server.server_port),flush=True);server.serve_forever()
