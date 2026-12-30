"""Ordinary two-resource reuse of a shared named scalar predicate across five forms."""
import hashlib,json,os,subprocess
from pathlib import Path
from tempfile import TemporaryDirectory
CLI=Path(os.environ['AIP_BIN']).resolve()
FORMS=('aip','e.ts','e.py','h.ts','h.py')
RESOURCES=(('GaugeReading','Id','level','recorded','validLevel','record'),('ValveSetting','Uuid','opening','inspected','validOpening','inspect'))

def sha(b): return hashlib.sha256(b).hexdigest()
def definitions(maximum=100, wrong=False):
    body=f'n >= 0 and n <= {maximum}'
    text=f'actor principal\npredicate calibratedLevel(n: Int) = {body}\n'
    obj={'actor':'principal','predicates':{'calibratedLevel':{'params':{'n':'Int'},'body':body}},'resources':{}}
    for name,id_kind,value,flag,check,transition in RESOURCES:
        call=f'calibratedLevel({"unknownLevel" if wrong and name=="ValveSetting" else value})'
        source=f'''resource {name} {{
 fields {{ id: {id_kind}; {value}: Int; {flag}: Bool }}
 rows read when true
 check {check} when {call}
 transition {transition} {{ from {flag} = false and calibratedLevel({value}); to {flag} = true; allow true }}
 expose apply {transition} {{ target id; bulk maxRows 1 }}
 expose read {{ select id,{value},{flag}; sort id; budget {{ rows 10; depth 1; cost 100; deadline 1s }} }}
}}
'''
        text+=source
        obj['resources'][name]={'fields':{'id':id_kind,value:'Int',flag:'Bool'},'rows':'true','checks':{check:call},'transitions':{transition:{'from':f'{flag} = false and calibratedLevel({value})','to':f'{flag} = true','allow':'true'}},'exposeApply':{transition:{'target':['id'],'bulkMaxRows':1}},'read':{'select':['id',value,flag],'sort':['id'],'budget':{'rows':10,'depth':1,'cost':100,'deadline':'1s'}}}
    host=json.dumps(obj,ensure_ascii=False,indent=2)
    return dict(zip(FORMS,(text,"import { aip } from '@aip/define';\nexport default aip`"+text+"`;\n",'from aip.define import aip\nSPEC = aip("""'+text+'""")\n',"import { define } from '@aip/define';\nexport const spec = define("+host+");\n",'from aip.define import define\nSPEC = define('+host+')\n')))

def run(*args,expect=0):
    result=subprocess.run([CLI,'service',*map(str,args)],capture_output=True,timeout=30)
    assert result.returncode==expect,(args,result.returncode,result.stdout,result.stderr)
    data=result.stdout if not expect else result.stderr
    value=json.loads(data); assert value['ok']==(not expect)
    return value,data

def main():
    receipt={'classification':'ordinary declaration parity and shared predicate edit, no runtime claim','cliSha256':sha(CLI.read_bytes()),'variants':{},'positiveCommands':0,'refusals':0}
    with TemporaryDirectory(prefix='aip-reuse-forms-') as tmp:
        base=Path(tmp)
        for label,max_n in [('base',100),('tighter',80),('invalid',100)]:
            p=base/label;p.mkdir()
            srcs=definitions(max_n,label=='invalid'); records={}; oracle={}
            for f,s in srcs.items(): (p/f'app.{f}').write_text(s)
            for form in FORMS:
                src=p/f'app.{form}'; record={'sourceSha256':sha(src.read_bytes())}
                if label=='invalid':
                    v,_=run('check',src,expect=1); assert v['code']=='DEF.INVALID_DEFINITION'; codes=sorted({d['code'] for d in v['diagnostics']}); record['codes']=codes
                    assert 'DEF.UNRESOLVED_NAME' in codes,(form,codes); receipt['refusals']+=1
                else:
                    b,_=run('check',src); assert not b['workers']['required']; receipt['positiveCommands']+=1; record['executionDigest']=b['executionDigest']; record['wires']={}
                    for wire in ('decimal','safe'):
                        diff,_=run('diff',src,'--against',p/'app.aip','--wire',wire,'--canonical'); assert not any(diff[key] for key in ('executionChanged','contractChanged','readOnlyContractChanged'))
                        cat,cat_bytes=run('catalog',src,'--public','--wire',wire); generated={}
                        assert set(cat['declarations']['resources'])=={r[0] for r in RESOURCES}
                        for lang in ('ts','python'):
                            out=p/('binding.ts' if lang=='ts' else 'binding.py'); g,_=run('gen',src,'--wire',wire,'--lang',lang,'--out',out); assert g['fingerprint']==cat['contractFingerprint']; generated[lang]=out.read_bytes()
                        receipt['positiveCommands']+=4
                        actual=(cat_bytes,generated['ts'],generated['python']); oracle.setdefault(wire,actual); assert actual==oracle[wire],(label,form,wire)
                        record['wires'][wire]={'fingerprint':cat['contractFingerprint'],'catalog':sha(cat_bytes),'ts':sha(generated['ts']),'python':sha(generated['python'])}
                records[form]=record
            receipt['variants'][label]=records
        assert receipt['variants']['base']['aip']['executionDigest']!=receipt['variants']['tighter']['aip']['executionDigest']
        for form in FORMS:
            for wire in ('decimal','safe'):
                v,_=run('diff',base/'tighter'/f'app.{form}','--against',base/'base'/f'app.{form}','--wire',wire,'--canonical'); assert v['executionChanged']; receipt['positiveCommands']+=1
        assert receipt['positiveCommands']==100 and receipt['refusals']==5
    print(json.dumps(receipt,indent=2,sort_keys=True))
if __name__=='__main__': main()
