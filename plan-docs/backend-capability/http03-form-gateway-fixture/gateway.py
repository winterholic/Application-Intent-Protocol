"""Narrow test-only form adapter. Native service remains sole object authority."""
import hashlib,http.client,json,os,re,shutil,tempfile,time
from http.server import BaseHTTPRequestHandler,HTTPServer
from pathlib import Path
from python_multipart import MultipartParser
from python_multipart.exceptions import MultipartParseError
MAX_FILE=65536;MAX_BODY=MAX_FILE+2048;MAX_META=256;MAX_HEADER=512;CHUNK=4096
DISK_FLOOR=1536*1024*1024
MIME_NAMES={'application/octet-stream':'payload.bin','text/plain':'payload.txt'}
class FormError(Exception):
 def __init__(self,code,status=400):self.code=code;self.status=status;super().__init__(code)
def require(test,code,status=400):
 if not test:raise FormError(code,status)
def unique_object(pairs):
 out={}
 for k,v in pairs:
  require(k not in out,'FORM.DUPLICATE_JSON_KEY')
  out[k]=v
 return out
def boundary_value(content_type):
 m=re.fullmatch(r'multipart/form-data; boundary=(?:([A-Za-z0-9_-]{8,60})|"([A-Za-z0-9_-]{8,60})")',content_type or '')
 require(m is not None,'FORM.CONTENT_TYPE')
 return (m.group(1) or m.group(2)).encode()
class TerminalGuard:
 """Independent strict envelope check; python-multipart still parses all parts."""
 def __init__(self,boundary,length):
  self.open=b'--'+boundary+b'\r\n';self.close=b'\r\n--'+boundary+b'--';self.length=length;self.seen=0;self.tail=b'';self.prefix=b'';self.found=0
 def feed(self,data):
  if len(self.prefix)<len(self.open):self.prefix=(self.prefix+data)[:len(self.open)]
  window=self.tail+data;base=self.seen-len(self.tail);self.seen+=len(data)
  start=0
  while (at:=window.find(self.close,start))>=0:
   pos=base+at;self.found+=1
   require(pos==self.length-len(self.close)-2 and self.found==1,'FORM.EARLY_OR_DUPLICATE_TERMINAL')
   start=at+1
  self.tail=window[-(len(self.close)-1):]
 def finish(self):
  require(self.seen==self.length and self.prefix==self.open and self.found==1 and self.tail.endswith(b'\r\n'),'FORM.INCOMPLETE_OR_TRAILING')
class Form:
 def __init__(self,boundary,total,stage):
  self.stage=Path(stage);self.guard=TerminalGuard(boundary,total);self.n=0;self.end=False;self.meta=None;self.path=None;self.file=None;self.size=0;self.digest=hashlib.sha256();self.field=b'';self.value=b'';self.headers={};self.kind=None;self.meta_body=bytearray()
  callbacks={x:getattr(self,x) for x in ['on_part_begin','on_header_field','on_header_value','on_header_end','on_headers_finished','on_part_data','on_part_end','on_end']}
  self.parser=MultipartParser(boundary,callbacks,max_size=MAX_BODY,max_header_count=2,max_header_size=MAX_HEADER)
 def on_part_begin(self):
  self.n+=1;require(self.n<=2,'FORM.PART_LIMIT');self.headers={};self.field=b'';self.value=b'';self.kind=None
 def on_header_field(self,d,s,e):
  self.field+=d[s:e];require(len(self.field)<=64,'FORM.HEADER_LIMIT')
 def on_header_value(self,d,s,e):
  self.value+=d[s:e];require(len(self.value)<=MAX_HEADER,'FORM.HEADER_LIMIT')
 def on_header_end(self):
  name=self.field.lower();require(name in (b'content-disposition',b'content-type'),'FORM.HEADER_UNKNOWN')
  require(name not in self.headers,'FORM.DUPLICATE_HEADER')
  self.headers[name]=self.value;self.field=b'';self.value=b''
 def on_headers_finished(self):
  require(set(self.headers)=={b'content-disposition',b'content-type'},'FORM.HEADER_REQUIRED')
  cd=self.headers[b'content-disposition'];ct=self.headers[b'content-type']
  if self.n==1:
   require(cd==b'form-data; name="metadata"' and ct==b'application/json','FORM.METADATA_PART')
   self.kind='metadata'
  else:
   require(self.meta is not None,'FORM.METADATA_REQUIRED')
   mime=self.meta['mediaType'];expected=f'form-data; name="file"; filename="{MIME_NAMES[mime]}"'.encode()
   require(cd==expected and ct==mime.encode(),'FORM.FILE_METADATA')
   require(shutil.disk_usage(self.stage).free>=DISK_FLOOR,'FORM.DISK_FLOOR',503)
   f=tempfile.NamedTemporaryFile(prefix='form-',suffix='.stage',dir=self.stage,delete=False,buffering=0)
   self.file=f;self.path=Path(f.name);self.kind='file'
 def on_part_data(self,d,s,e):
  b=d[s:e]
  if self.kind=='metadata':
   require(len(self.meta_body)+len(b)<=MAX_META,'FORM.METADATA_LIMIT',413);self.meta_body.extend(b)
  elif self.kind=='file':
   require(self.size+len(b)<=MAX_FILE,'FORM.FILE_LIMIT',413);self.file.write(b);self.size+=len(b);self.digest.update(b)
  else:raise FormError('FORM.PART_INVALID')
 def on_part_end(self):
  if self.kind=='metadata':
   try:m=json.loads(self.meta_body.decode('utf-8'),object_pairs_hook=unique_object)
   except (UnicodeDecodeError,json.JSONDecodeError):raise FormError('FORM.METADATA_JSON')
   require(isinstance(m,dict) and set(m)=={'label','mediaType'} and isinstance(m['label'],str) and re.fullmatch(r'[A-Za-z0-9 _-]{1,64}',m['label']) is not None,'FORM.METADATA_FIELDS')
   require(isinstance(m['mediaType'],str) and m['mediaType'] in MIME_NAMES,'FORM.MIME')
   self.meta=m
  elif self.kind=='file':
   require(self.size>0,'FORM.EMPTY_FILE');self.file.flush();os.fsync(self.file.fileno());self.file.close()
  else:raise FormError('FORM.PART_INVALID')
 def on_end(self):self.end=True
 def feed(self,data):
  self.guard.feed(data)
  try:require(self.parser.write(data)==len(data),'FORM.BODY_LIMIT',413)
  except MultipartParseError:raise FormError('FORM.PARSE_INVALID')
 def finish(self):
  self.parser.finalize()
  self.guard.finish()
  require(self.end and self.n==2 and self.meta is not None and self.file is not None and self.file.closed and self.path is not None and self.size>0,'FORM.INCOMPLETE')
  require(self.path.stat().st_size==self.size,'FORM.STAGE_LENGTH')
 def cleanup(self):
  if self.file and not self.file.closed:self.file.close()
  if self.path:self.path.unlink(missing_ok=True)
class LocalGateway(HTTPServer):
 def __init__(self,addr,stage,native):
  super().__init__(addr,Handler);self.stage=Path(stage);self.native=native;self.records=[]
 def record(self,entry):
  self.records.append(entry)
class Handler(BaseHTTPRequestHandler):
 protocol_version='HTTP/1.0'
 def log_message(self,*args):pass
 def respond(self,status,obj):
  data=json.dumps(obj,separators=(',',':')).encode()
  self.send_response(status);self.send_header('Content-Type','application/json');self.send_header('Cache-Control','private, no-store');self.send_header('Content-Length',str(len(data)));self.end_headers()
  self.wfile.write(data)
 def single(self,name):
  values=self.headers.get_all(name,[]);require(len(values)<=1,'FORM.DUPLICATE_HTTP_HEADER')
  return values[0] if values else None
 def native(self,path,body,content_type,length,auth,fp):
  require(shutil.disk_usage(self.server.stage).free>=DISK_FLOOR,'FORM.DISK_FLOOR',503)
  c=http.client.HTTPConnection(*self.server.native,timeout=8)
  try:
   h={'Content-Type':content_type,'Content-Length':str(length)}
   if auth is not None:h['Authorization']=auth
   if fp is not None:h['x-aip-contract']=fp
   c.request('POST',path,body=body,headers=h);r=c.getresponse();raw=r.read(16385);require(len(raw)<=16384,'FORM.NATIVE_RESPONSE_LIMIT',502)
   return r.status,json.loads(raw)
  finally:c.close()
 def do_POST(self):
  form=None;entry={'route':self.path,'session_calls':0,'put_calls':0,'stage_bytes':0}
  deadline=time.monotonic()+8
  try:
   require(self.path=='/fixture/upload','FORM.ROUTE',404)
   require(self.single('Transfer-Encoding') is None and self.single('Content-Encoding') is None and self.single('Expect') is None,'FORM.FRAMING')
   length=self.single('Content-Length');require(length is not None and re.fullmatch(r'[1-9][0-9]{0,7}',length),'FORM.LENGTH',411)
   total=int(length);require(total<=MAX_BODY,'FORM.BODY_LIMIT',413)
   boundary=boundary_value(self.single('Content-Type'))
   auth=self.single('Authorization');fp=self.single('x-aip-contract')
   require(auth is None or (isinstance(auth,str) and len(auth)<=4096 and auth.startswith('Bearer ')),'FORM.AUTH',401)
   require(fp is not None and re.fullmatch(r'[0-9a-f]{64}',fp),'FORM.CONTRACT',400)
   entry['session_calls']+=1;status,session=self.native('/session',b'{}','application/json',2,auth,fp)
   entry['session_result']=session.get('code','ok')
   if not session.get('ok'):self.respond(401,session);entry['code']=session.get('code');entry['status']=401;return
   require(session['principal']['actorId'] is not None,'FORM.AUTH',401)
   form=Form(boundary,total,self.server.stage)
   remain=total
   while remain:
    left=deadline-time.monotonic();require(left>0,'FORM.TIMEOUT',408);self.connection.settimeout(left)
    try:data=self.rfile.read1(min(CHUNK,remain))
    except TimeoutError:raise FormError('FORM.TIMEOUT',408)
    require(bool(data),'FORM.DISCONNECTED');remain-=len(data)
    form.feed(data)
   form.finish();entry['stage_bytes']=form.size;entry['stage_sha']=form.digest.hexdigest()
   require(time.monotonic()<deadline,'FORM.TIMEOUT',408)
   entry['put_calls']+=1
   with form.path.open('rb') as f:status,result=self.native('/objects/put',f,form.meta['mediaType'],form.size,auth,fp)
   entry['native_status']=status;entry['native_code']=result.get('code','ok')
   if status==201:
    require(result.get('ok') is True and result['size']==form.size and result['etag']==form.digest.hexdigest() and result['contentType']==form.meta['mediaType'],'FORM.NATIVE_RECEIPT',502)
    # Application form label is echoed only. It is NOT stored as native metadata or business state.
    result={'ok':True,'id':result['id'],'size':result['size'],'etag':result['etag'],'contentType':result['contentType'],'label':form.meta['label']}
   entry['code']=result.get('code','ok');entry['status']=status;self.respond(status,result)
  except FormError as e:
   entry['code']=e.code;entry['status']=e.status
   try:self.respond(e.status,{'ok':False,'code':e.code})
   except (BrokenPipeError,ConnectionResetError,OSError):pass
  except (BrokenPipeError,ConnectionResetError,TimeoutError,OSError,http.client.HTTPException,json.JSONDecodeError,KeyError) as e:
   entry['code']='FORM.TRANSPORT_UNKNOWN' if entry['put_calls'] else 'FORM.DISCONNECTED';entry['status']=502
   # Never retry or claim a committed object was rolled back on lost native response.
   try:self.respond(502,{'ok':False,'code':entry['code']})
   except OSError:pass
  finally:
   if form is not None:
    entry['stage_bytes']=max(entry['stage_bytes'],form.size);form.cleanup()
   entry['stage_empty']=not any(self.server.stage.iterdir())
   self.server.record(entry)
