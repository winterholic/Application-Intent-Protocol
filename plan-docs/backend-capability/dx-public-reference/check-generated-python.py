"""Validate actual generated Python source via AST. Not runtime product HTTP."""
import ast,json,re
from pathlib import Path
D=Path(__file__).parent/'actual'
def dicts(source):
 out={}
 for item in ast.parse(source).body:
  if isinstance(item,ast.Assign) and len(item.targets)==1 and isinstance(item.targets[0],ast.Name) and isinstance(item.value,ast.Call) and isinstance(item.value.func,ast.Name) and item.value.func.id=="TypedDict" and len(item.value.args)>=2 and isinstance(item.value.args[1],ast.Dict):
   out[item.targets[0].id]={k.value:ast.unparse(v) for k,v in zip(item.value.args[1].keys,item.value.args[1].values)}
 return out
def stem(name):
 return ''.join(x[:1].upper()+x[1:] for x in name.split('_'))
def verify_fields(types,expected):
 assert set(types)==set(expected),(set(types),set(expected))
 for n,descriptor in expected.items():
  t=types[n]
  # Existing generated Python includes Optional or Union/None for nullable values.
  if descriptor['nullable']:
   assert ('Optional[' in t or 'None' in t),(n,t,descriptor)
  else:
   assert 'Optional[' not in t and 'None' not in t,(n,t,descriptor)
  plain=t.removeprefix('NotRequired[').removeprefix('Optional[')
  if descriptor['type'] in ('Text','Email','Url','Time','Date','Decimal','Int64'): assert plain.startswith('str'),(n,t,descriptor)
  if descriptor['type']=='Bool': assert plain.startswith('bool'),(n,t,descriptor)
  if descriptor['type']=='Int': assert plain.startswith('int'),(n,t,descriptor)
checks=0
for file in sorted(D.glob('*.reference.json')):
 stem_path=file.name.removesuffix('.reference.json')
 r=json.loads(file.read_text())
 p=(D/(stem_path+'.py')).read_text()
 fields=dicts(p)
 assert re.search(r'ID_WIRE = "([^"]+)"',p).group(1)==r['idWire']
 for name,desc in r['families']['read'].items():verify_fields(fields[stem(name)+'Row'],desc['fields'])
 for name,desc in r['families']['apply'].items():
  resource,action=name.split('.'); prefix=stem(resource)+stem(action)
  for side,group in desc.items():verify_fields(fields[prefix+{'patch':'Values','input':'Input','expect':'Expect'}[side]],group)
 for name,desc in r['families']['create'].items():
  verify_fields(fields[stem(name)+'CreateValues'],desc['fields'])
  for k in desc['optional']:assert 'NotRequired[' in fields[stem(name)+'CreateValues'][k]
 checks+=1;print('PASS',stem_path,'actual generated Python common typed direct members/wire')
print(f'{checks}/{checks} actual generated Python source parity checks PASS')
