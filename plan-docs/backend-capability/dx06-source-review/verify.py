from pathlib import Path
import json
p=Path(__file__).parent
a=json.loads((p/'actual.json').read_text()); c=json.loads((p/'controls.json').read_text())
count=0
def eq(n,a,b):
 global count
 assert a==b,(n,a,b)
 count+=1; print('PASS',n)
eq('exact three canonical literal projection call sites',[(x['file'],x['function'],x['read'],x['fields']) for x in a['readCalls']],[('orders-shopb.mjs','placeAtomic','Product',['id','price','stock']),('storefront.mjs','checkout','Product',['id','price','stock']),('storefront.mjs','cancelAndRestock','OrderLine',['id','product','qty'])])
eq('exact same Product structural group with distinct filters',[[x['function'],x['filterShape']] for x in a['structuralReadGroups'][0]],[['placeAtomic',[{'field':'id','op':'eq'}]],['checkout',[{'field':'id','op':'in'}]]])
eq('only one cross-app read group',len(a['structuralReadGroups']),1)
eq('exact six existing transition call sites',[(x['function'],x['resource'],x['transition']) for x in a['transitionCalls']],[('placeAtomic','Product','take'),('placeAtomic','Order','settle'),('checkout','Product','take'),('checkout','Order','setTotal'),('cancelAndRestock','Order','cancel'),('cancelAndRestock','Product','giveBack')])
eq('only existing Product.take shared reference',[[x['function'],x['resource'],x['transition']] for x in a['existingTransitionReuseGroups'][0]],[['placeAtomic','Product','take'],['checkout','Product','take']])
eq('only one shared primitive group',len(a['existingTransitionReuseGroups']),1)
eq('all mixed effects explicitly nonreplacement',all(x['mixedEffects'] and not x['replacementEligible'] for x in a['readCalls']),True)
eq('all three real orchestration functions not pure',len(a['mixedEffectFunctions']),3)
eq('comment/string/dynamic/duplicate/nested/nonctx ignored',[(x['read'],x['function']) for x in c['readCalls']],[('Product','controls')])
eq('mixed control explicitly unsafe',[(x['mixedEffects'],x['replacementEligible']) for x in c['readCalls']],[(True,False)])
eq('declared transition reference retained',[(x['resource'],x['transition'],x['replacementEligible']) for x in c['transitionCalls']],[('Product','take',False)])
eq('single file no cross-app repetition',c['structuralReadGroups'],[])
print('SUMMARY',count,'/',count)
