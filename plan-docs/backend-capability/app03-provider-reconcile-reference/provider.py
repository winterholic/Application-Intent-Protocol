"""Synthetic commerce-specific local effect history; fictitious stock units, no actual provider."""
import sqlite3,os,time,json,hmac,hashlib,socket,http.server,sys
from pathlib import Path
D=Path(__file__).parent
REQ=b'fixture-request-key-not-real-0000000001';RECEIPT=b'fixture-receipt-key-not-real-000000001'
def pack(o):return json.dumps(o,separators=(',',':'),sort_keys=True).encode()
def sign(k,raw):return hmac.new(k,raw,hashlib.sha256).hexdigest()
def db():
 c=sqlite3.connect(D/'provider.sqlite',timeout=8);c.execute('CREATE TABLE IF NOT EXISTS effects(identity TEXT PRIMARY KEY, body TEXT NOT NULL)');c.execute('CREATE TABLE IF NOT EXISTS observations(n INTEGER PRIMARY KEY, identity TEXT, action TEXT, result TEXT)');return c
def valid(e):
 if set(e)!={'identity','order','subject','kind','reference','units'}:return False
 order=e['order'];kind=e['kind'];ref=e['reference']
 return order in ('1','2','3') and kind in ('capture','refund','settle') and e['subject']=='fixture-owner-'+{'1':'1','2':'1','3':'3'}[order] and ref=={'capture':100,'refund':200,'settle':300}[kind]+int(order) and e['identity']==kind+'-'+str(ref) and e['units']=={'1':3,'2':4,'3':2}[order]
class H(http.server.BaseHTTPRequestHandler):
 def reply(self,status,out):
  raw=pack(out);self.send_response(status);self.send_header('Content-Type','application/json');self.send_header('X-Test-Receipt',sign(RECEIPT,raw));self.end_headers();self.wfile.write(raw)
 def do_POST(self):
  n=int(self.headers.get('Content-Length','0'))
  if not 0<n<4096:return self.reply(400,{'status':'BAD_BODY'})
  raw=self.rfile.read(n)
  if not hmac.compare_digest(sign(REQ,raw),self.headers.get('X-Test-Request','')):return self.reply(403,{'status':'BAD_SIGNATURE'})
  e=json.loads(raw)
  if not valid(e):return self.reply(403,{'status':'AUTHORIZATION_MISMATCH'})
  ident=e['identity']
  with db() as c:
   c.execute('BEGIN IMMEDIATE'); prior=c.execute('SELECT body FROM effects WHERE identity=?',(ident,)).fetchone()
   if self.path=='/attempt':
    if prior:
     result='REPLAY' if json.loads(prior[0])==e else 'CONFLICT';c.execute('INSERT INTO observations(identity,action,result) VALUES(?,?,?)',(ident,'attempt',result));c.commit();return self.reply(200 if result=='REPLAY' else 409,{**e,'status':'CONFIRMED' if result=='REPLAY' else 'CONFLICT'})
    if ident=='capture-103':
     c.execute('INSERT INTO observations(identity,action,result) VALUES(?,?,?)',(ident,'attempt','DECLINED'));c.commit();return self.reply(200,{**e,'status':'DECLINED'})
    c.execute('INSERT INTO effects VALUES(?,?)',(ident,pack(e).decode()))
    drop=ident in ('capture-101','refund-201','capture-102');c.execute('INSERT INTO observations(identity,action,result) VALUES(?,?,?)',(ident,'attempt','DROP_AFTER_COMMIT' if drop else 'CONFIRMED'));c.commit()
    if drop:self.connection.shutdown(socket.SHUT_RDWR);self.connection.close();return
    return self.reply(200,{**e,'status':'CONFIRMED'})
   if self.path=='/status':
    count=c.execute("SELECT count(*) FROM observations WHERE identity=? AND action='status'",(ident,)).fetchone()[0]
    # Controlled authoritative store visibility uncertainty: first status for capture-102 unknown, despite durable effect.
    if ident=='capture-102' and count==0:out={**e,'status':'UNKNOWN'}
    elif prior and json.loads(prior[0])==e:out={**json.loads(prior[0]),'status':'CONFIRMED'}
    elif prior:out={**e,'status':'CONFLICT'}
    else:out={**e,'status':'UNKNOWN'}
    c.execute('INSERT INTO observations(identity,action,result) VALUES(?,?,?)',(ident,'status',out['status']));c.commit();return self.reply(200,out)
   return self.reply(404,{'status':'NO_ROUTE'})
 def log_message(self,*a):pass
if __name__=='__main__':
 with db():pass
 server=http.server.ThreadingHTTPServer(('127.0.0.1',0),H);print('127.0.0.1:'+str(server.server_port),flush=True);server.serve_forever()
