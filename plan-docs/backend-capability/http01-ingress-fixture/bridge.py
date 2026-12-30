"""Test-only loopback HTTP boundary translating two fixed REST paths, not an AIP product route."""
import json,re,urllib.request,urllib.error
from http.server import BaseHTTPRequestHandler,ThreadingHTTPServer
from urllib.parse import urlsplit,parse_qsl
MAX_BODY=4096
class BridgeError(Exception):
    def __init__(self,code):self.code=code
def unique_object(pairs):
    out={}
    for k,v in pairs:
        if k in out:raise BridgeError('BRIDGE.DUPLICATE_JSON_KEY')
        out[k]=v
    return out
def invalid_constant(_):raise BridgeError('BRIDGE.INVALID_JSON')
def map_request(method,path,headers,raw_body):
    u=urlsplit(path)
    m=re.fullmatch(r'/fixture/tasks/([1-9][0-9]{0,18})',u.path)
    if not m or u.scheme or u.netloc or u.fragment or int(m[1])>9223372036854775807:raise BridgeError('BRIDGE.BAD_ROUTE')
    id=m[1]
    for k in ('authorization','x-aip-contract','idempotency-key','x-request-id','content-type','content-length'):
        if len(headers.get_all(k,[]))>1:raise BridgeError('BRIDGE.DUPLICATE_HEADER')
    out_headers={k:headers[k] for k in ('authorization','x-aip-contract','x-request-id') if k in headers}
    if method=='GET':
        if raw_body:raise BridgeError('BRIDGE.BAD_BODY')
        try:pairs=parse_qsl(u.query,strict_parsing=True,keep_blank_values=True,max_num_fields=3)
        except ValueError:raise BridgeError('BRIDGE.BAD_QUERY')
        if len(pairs)>1 or any(k!='limit' or not re.fullmatch(r'[1-9][0-9]{0,3}',v) for k,v in pairs):raise BridgeError('BRIDGE.BAD_QUERY')
        q={'read':'Task','select':['id','title','description','assignee','priority','version'],'filter':[{'field':'id','op':'eq','value':id}],'sort':[{'field':'id','dir':'asc'}]}
        if pairs:q['limit']=int(pairs[0][1])
        return '/read',{'query':q},out_headers
    if method!='PATCH':raise BridgeError('BRIDGE.BAD_METHOD')
    if u.query:raise BridgeError('BRIDGE.BAD_QUERY')
    if headers.get('content-type','').split(';')[0].strip().lower()!='application/json':raise BridgeError('BRIDGE.BAD_CONTENT_TYPE')
    try:body=json.loads(raw_body.decode('utf-8'),object_pairs_hook=unique_object,parse_constant=invalid_constant)
    except (UnicodeError,ValueError,RecursionError):raise BridgeError('BRIDGE.INVALID_JSON')
    if type(body) is not dict or 'version' not in body or type(body['version']) is not int or not set(body)<={'version','title','description','assignee','priority'}:raise BridgeError('BRIDGE.BAD_BODY')
    request={'apply':'Task.edit','target':{'ids':[id]},'expect':{'version':body['version']},'values':{k:v for k,v in body.items() if k!='version'}}
    mapped={'request':request}
    if 'idempotency-key' in headers:mapped['key']=headers['idempotency-key']
    return '/apply',mapped,out_headers
class LocalGateway(ThreadingHTTPServer):
    def __init__(self,base):
        assert re.fullmatch(r'http://127\.0\.0\.1:\d+',base)
        self.base=base;self.forwarded=[]
        super().__init__(('127.0.0.1',0),Handler)
class Handler(BaseHTTPRequestHandler):
    def log_message(self,*a):pass
    def respond(self,status,obj,request_id=None):
        b=json.dumps(obj,ensure_ascii=False).encode('utf-8')
        self.send_response(status);self.send_header('Content-Type','application/json');self.send_header('Content-Length',str(len(b)));self.send_header('Cache-Control','private, no-store')
        if request_id and re.fullmatch(r'[A-Za-z0-9._-]{1,100}',request_id):self.send_header('X-Request-Id',request_id)
        self.end_headers();self.wfile.write(b)
    def handle_route(self):
        try:
            if self.headers.get('Transfer-Encoding'):raise BridgeError('BRIDGE.BAD_FRAMING')
            length=self.headers.get('Content-Length','0')
            if not re.fullmatch(r'[0-9]{1,7}',length) or int(length)>MAX_BODY:raise BridgeError('BRIDGE.BODY_LIMIT')
            raw=self.rfile.read(int(length))
            if len(raw)!=int(length):raise BridgeError('BRIDGE.BAD_BODY')
            path,body,heads=map_request(self.command,self.path,self.headers,raw)
        except BridgeError as e:
            return self.respond(400,{'ok':False,'code':e.code})
        # No auth logic, no auto-generated fingerprint/key, no rewrite of native errors.
        # Fixed local upstream, explicit allowlist; no redirects followed.
        req=urllib.request.Request(self.server.base+path,data=json.dumps(body).encode(),headers={'content-type':'application/json',**heads},method='POST')
        self.server.forwarded.append({'path':path,'request':body,'authorization_present':'authorization' in heads,'contract':heads.get('x-aip-contract'),'request_id':heads.get('x-request-id')})
        class NoRedirect(urllib.request.HTTPRedirectHandler):
            def redirect_request(self,*a,**kw):return None
        opener=urllib.request.build_opener(urllib.request.ProxyHandler({}),NoRedirect())
        try:response=opener.open(req,timeout=10)
        except urllib.error.HTTPError as e:response=e
        except (OSError,urllib.error.URLError):return self.respond(502,{'ok':False,'code':'BRIDGE.UPSTREAM_UNKNOWN'})
        with response:
            status=response.status;obj=json.load(response);request_id=response.headers.get('x-request-id')
        return self.respond(status,obj,request_id)
    do_GET=do_PATCH=do_POST=do_PUT=do_DELETE=handle_route
