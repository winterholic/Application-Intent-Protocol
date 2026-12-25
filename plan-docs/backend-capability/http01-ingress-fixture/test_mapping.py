from email.message import Message
from bridge import map_request,BridgeError
def heads(*pairs):
    h=Message()
    for k,v in pairs:h[k]=v
    return h
def reject(name,method,path,h,body,code):
    try:map_request(method,path,h,body)
    except BridgeError as e:assert e.code==code,(name,e.code,code)
    else:raise AssertionError(name)
    print('PASS',name)
h=heads(('authorization','Bearer synthetic'),('x-aip-contract','synthetic-fingerprint'),('idempotency-key','stable-key'),('content-type','application/json'),('x-aip-actor','not-authorized'))
p,b,forwarded=map_request('GET','/fixture/tasks/9223372036854775807?limit=51',h,b'')
assert p=='/read' and b['query']['filter'][0]['value']=='9223372036854775807' and b['query']['limit']==51
assert forwarded=={'authorization':'Bearer synthetic','x-aip-contract':'synthetic-fingerprint'}
p,b,forwarded=map_request('PATCH','/fixture/tasks/1',h,b'{"version":0,"description":null}')
assert p=='/apply' and b=={'key':'stable-key','request':{'apply':'Task.edit','target':{'ids':['1']},'expect':{'version':0},'values':{'description':None}}}
p,b,_=map_request('PATCH','/fixture/tasks/1',h,b'{"version":0,"title":"x"}')
assert 'description' not in b['request']['values']
p,b,forwarded=map_request('PATCH','/fixture/tasks/1',heads(('content-type','application/json')),b'{"version":0,"priority":7}')
assert 'key' not in b and forwarded=={} and b['request']['values']['priority']==7
print('PASS four positive pure mappings, no auth/fingerprint/key synthesis; semantics forwarded')
for raw in ['/fixture/tasks/0','/fixture/tasks/01','/fixture/tasks/9223372036854775808','/fixture/tasks%2F1','/fixture/tasks/1/','//fixture/tasks/1','/fixture/tasks/1#x']:
 reject(raw,'GET',raw,h,b'','BRIDGE.BAD_ROUTE')
for raw in ['?limit=0','?limit=1&limit=2','?actor=1','?limit=','?limit=1&']:
 reject(raw,'GET','/fixture/tasks/1'+raw,h,b'','BRIDGE.BAD_QUERY')
reject('method','POST','/fixture/tasks/1',h,b'{}','BRIDGE.BAD_METHOD')
reject('duplicate auth','GET','/fixture/tasks/1',heads(('Authorization','A'),('authorization','B')),b'','BRIDGE.DUPLICATE_HEADER')
reject('duplicate key','PATCH','/fixture/tasks/1',heads(('Idempotency-Key','A'),('idempotency-key','B')),b'','BRIDGE.DUPLICATE_HEADER')
reject('duplicate JSON','PATCH','/fixture/tasks/1',h,b'{"version":0,"title":"a","title":"b"}','BRIDGE.DUPLICATE_JSON_KEY')
reject('nullable version','PATCH','/fixture/tasks/1',h,b'{"version":null}','BRIDGE.BAD_BODY')
reject('boolean version','PATCH','/fixture/tasks/1',h,b'{"version":true}','BRIDGE.BAD_BODY')
reject('unknown patch key','PATCH','/fixture/tasks/1',h,b'{"version":0,"actor":1}','BRIDGE.BAD_BODY')
reject('invalid JSON','PATCH','/fixture/tasks/1',h,b'{"version":0,','BRIDGE.INVALID_JSON')
reject('invalid constant','PATCH','/fixture/tasks/1',h,b'{"version":0,"priority":NaN}','BRIDGE.INVALID_JSON')
reject('content type','PATCH','/fixture/tasks/1',heads(('content-type','text/plain')),b'{"version":0}','BRIDGE.BAD_CONTENT_TYPE')
