import json,sys,re
from pathlib import Path
from scalar_source import cli,scalar,require,WIRES,FINGERPRINT
from policy import RESOURCE,TRANSITION,FIELDS,STYLES,ERROR_PRESENTATION,RESPONSE_HEADERS
from jsonschema import Draft202012Validator as V
def norm(d):
 require(set(d)=={'range','ty'},'unexpected input descriptor')
 t=d['ty'];nullable=t.endswith('?');t=t.removesuffix('?');kind='Ref' if re.fullmatch(r'Ref<[^>]+>',t) else t
 out={'type':kind,'nullable':nullable}
 if d['range'] is not None:out['range']=d['range']
 return out
def obj(props,required=None):
 return {'type':'object','properties':props,'required':sorted(props) if required is None else sorted(required),'additionalProperties':False}
def generate(cat,registry):
 require(cat['ok'] is True and cat['catalogVersion']=='aip-definition-catalog/1' and cat['scope']=='local-definition' and cat['availabilityScope']=='declared-only' and cat['idWire']==WIRES['decimal'] and FINGERPRINT.fullmatch(cat['contractFingerprint']) and not any(cat[x] for x in ('adapterChecked','deploymentChecked','dependenciesChecked')),'invalid local catalog')
 rd=cat['readDescriptors'][RESOURCE];r=cat['read'][RESOURCE];ad=cat['applyInputDescriptors'][TRANSITION]
 require(rd['root'] is True and r['root'] is True and 'id.eq' in r['filter'] and 'id' in r['sort'] and set(FIELDS)<=set(r['select']) and set(FIELDS)<=set(rd['fields']) and TRANSITION in cat['apply'],'fixed mapping no longer exposed')
 require(set(ad)=={'expect','patch'} and set(ad['expect'])=={'version'} and set(ad['patch'])==set(FIELDS)-{'id','version'},'fixed transition mapping changed')
 input_desc={k:norm(v) for k,v in (ad['expect']|ad['patch']).items()}
 req=obj({k:scalar(v,cat['idWire']) for k,v in input_desc.items()},ad['expect'])
 row={}
 for k in FIELDS:
  d=dict(rd['fields'][k])
  # Read descriptors lack ranges. Reuse matching field/expect descriptor's range
  # only when type and nullability identity are exact. Else retain read descriptor.
  if k in input_desc:
   matching=input_desc[k]
   require({x:y for x,y in matching.items() if x!='range'}==d,'read/apply field descriptor drift')
   d=matching
  row[k]=scalar(d,cat['idWire'])
 id_schema=scalar(rd['fields']['id'],cat['idWire'])
 id_schema={'allOf':[id_schema,{'not':{'const':'0'}}]}
 row['id']=id_schema
 read=obj({'rows':{'type':'array','items':obj(row),'maxItems':1}})
 receipt=obj({'changed':{'type':'array','items':id_schema,'maxItems':1},'unchanged':{'type':'array','items':id_schema,'maxItems':1},'replayed':{'type':'boolean'}})
 receipt['oneOf']=[{'properties':{'changed':{'minItems':1},'unchanged':{'maxItems':0}}},{'properties':{'changed':{'maxItems':0},'unchanged':{'minItems':1}}}]
 wire={v['code']:v for v in registry if v['area']=='wire' and v['kind']=='wire'}
 errors={}
 for code,(status,message) in ERROR_PRESENTATION.items():
  require(code in wire and wire[code]['retry'] in {'never','later','check-first','reauthenticate'},'wire registry drift')
  errors[code]={'status':status,'message':message,'retry':wire[code]['retry']}
 def err(style,status,write):
  rows=[(code,v['message'],v['retry']) for code,v in errors.items() if v['status']==status]
  if status==400:rows.append(('BRIDGE.BAD_REQUEST','Invalid request','never'))
  if status==502:rows.append(('BRIDGE.UPSTREAM_PROTOCOL','Invalid upstream response; outcome unconfirmed' if write else 'Invalid upstream response','check-first' if write else 'never'))
  clauses=[]
  for code,msg,retry in rows:
   data=obj({'code':{'const':code},'message':{'const':msg},'retry':{'const':retry}})
   if style=='fast':data=obj({'detail':data})
   else:data['properties']['statusCode']={'const':status};data['required'].append('statusCode')
   clauses.append(data)
  return {'oneOf':clauses}
 statuses=sorted({x['status'] for x in errors.values()}|{400,502})
 schemas={'Patch':req,'Read':read,'Receipt':receipt}
 paths={}
 for style in STYLES:
  ops={}
  for method,write in [('get',False),('patch',True)]:
   params=[{'name':'task_id','in':'path','required':True,'schema':id_schema},{'name':'x-aip-contract','in':'header','required':True,'schema':{'const':cat['contractFingerprint']}},{'name':'x-request-id','in':'header','required':False,'schema':{'type':'string','pattern':r'^[A-Za-z0-9._-]{1,100}$'}}]
   if write:params.append({'name':'idempotency-key','in':'header','required':True,'schema':{'type':'string','minLength':1}})
   else:params.append({'name':'limit','in':'query','required':False,'schema':{'type':'integer','minimum':1,'maximum':rd['maxRows']}})
   responses={'200':{'description':'Typed authorized result','headers':RESPONSE_HEADERS,'content':{'application/json':{'schema':{'$ref':'#/components/schemas/'+('Receipt' if write else 'Read')}}}}}
   for status in statuses:
    key=f'{style}_{method}_{status}';schemas[key]=err(style,status,write);responses[str(status)]={'description':'Selected safe error shape; route reachability not inferred','headers':RESPONSE_HEADERS,'content':{'application/json':{'schema':{'$ref':'#/components/schemas/'+key}}}}
   op={'operationId':style+'_'+method+'_task','security':[{'bearerAuth':[]}]+([] if write else [{}]),'parameters':params,'responses':responses}
   if write:op['requestBody']={'required':True,'content':{'application/json':{'schema':{'$ref':'#/components/schemas/Patch'}}}}
   ops[method]=op
  paths['/'+style+'/tasks/{task_id}']=ops
 for x in schemas.values():V.check_schema(x)
 return {'openapi':'3.1.0','info':{'title':'Bounded option-A Task compatibility fixture','version':'1','description':'Local sample, not generic AIP API; authorization, JSON lexical validation, native budget and journal remain authoritative.'},'x-aip-contract':cat['contractFingerprint'],'x-aip-id-wire':cat['idWire'],'x-aip-execution-digest':cat['executionDigest'],'x-aip-error-mapping':errors,'x-aip-policy':{'resource':RESOURCE,'transition':TRANSITION,'selectedFields':list(FIELDS),'responseMediaType':'application/json','responseHeaderAllowlist':['content-type','content-length','cache-control','x-request-id'],'nativeAuthority':'runtime; catalog declared-only'},'components':{'securitySchemes':{'bearerAuth':{'type':'http','scheme':'bearer'}},'schemas':schemas},'paths':paths}
def main():
 aip=Path(sys.argv[1]).resolve();definition=Path(sys.argv[2]).resolve()
 cat=cli(aip,['service','catalog',str(definition),'--wire','decimal']);reg=cli(aip,['diagnostics','--area','wire','--json']);doc=generate(cat,reg)
 print(json.dumps(doc,indent=2,sort_keys=True))
if __name__=='__main__':main()
