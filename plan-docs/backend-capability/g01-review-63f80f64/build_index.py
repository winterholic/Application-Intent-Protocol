import argparse, copy, csv, hashlib, json, pathlib, re, tempfile, unittest
ROOT=pathlib.Path(__file__).resolve().parent

def read_json(path): return json.loads(path.read_text())
def unique_map(rows,label):
    out={}
    for row in rows:
        i=row['id']
        if i in out: raise ValueError(f'duplicate {label}: {i}')
        out[i]=row
    return out
def require(ok,msg):
    if not ok: raise ValueError(msg)

def build(scope,wbs,metadata,groups,batches,manifest_source):
    rows=unique_map(scope['capabilities'],'audit ID')
    tasks=unique_map(scope['tasks'],'WBS ID')
    original=unique_map(manifest_source['rows'],'scope ID')
    require(len(rows)==107 and set(rows)==set(original),'audit rows missing/extra')
    require(len(tasks)==126,'WBS count changed')
    require(len(groups)==36 and set(groups)=={r['id'] for r in scope['evidenceGroups']},'group missing/extra')
    expected_unlinked={i for i,r in rows.items() if not r['auditEvidenceIds']}
    batch_by_id={}
    for k,b in batches.items():
        for i in b['ids']:
            require(i not in batch_by_id,'duplicate reconciliation ID '+i)
            batch_by_id[i]=k
        require(b['integratedBlob'] is not None,'batch not integrated at reviewed baseline '+k)
    require(set(batch_by_id)==expected_unlinked and len(expected_unlinked)==26,'unlinked reconciliation mismatch')
    require(set(metadata['unlinkedPaths'])==expected_unlinked and set(metadata['unlinkedGaps'])==expected_unlinked,'unlinked source/gap mismatch')
    require(sum(1 for r in rows.values() if r['historical'] is not None)==105,'historical 105 denominator changed')
    require({i for i,r in rows.items() if r['historical'] is None}=={'K01','K02'},'additional IDs mismatch')
    require(scope['canonicalCounts']['acceptedBacklogTasks']==36,'canonical DONE changed')
    require(scope['officialSupportAudit']['total']==19,'formal support denominator changed')
    pinmap=scope['sources']
    result={}
    for i,row in rows.items():
        curr=row['currentScopeReview']
        require(curr==original[i],f'scope manifest difference {i}')
        old=row['historicalTaskIds']; new=row['currentTaskIds']
        require(new and len(set(new))==len(new) and all(t in tasks for t in new),f'unknown/duplicate current WBS {i}')
        require(len(set(old))==len(old) and all(t in tasks for t in old),f'unknown/duplicate historical WBS {i}')
        expected_groups=row['auditEvidenceIds']
        require(set(expected_groups)==set(curr['ledgerEvidenceIds']) and len(set(expected_groups))==len(expected_groups),f'ledger mismatch {i}')
        require(all(v in groups for v in expected_groups),f'unknown group {i}')
        sources={}
        for key in curr['sourceRefs']:
            require(key in pinmap,f'unknown source key {i}:{key}')
            p=pinmap[key]
            require(re.fullmatch('[0-9a-f]{40}',p['blob']) is not None,f'missing exact source blob {i}:{key}')
            sources[key]=p
        require(sources,f'no source provenance {i}')
        if row['historical'] is None:
            reason='Additional K-series audit row retained explicitly; not fabricated as an October matrix ID. Canonical checklist maps to '+', '.join(new)+'.'
        elif set(old)==set(new):
            reason='Retained existing mapping because historical crosswalk and canonical current checklist agree. Preserve historical ID and scoped current product assessment.'
        else:
            reason='Retain historical crosswalk as history; canonical checklist maps this feature by current scope to '+', '.join(new)+'. Old-only '+(', '.join(sorted(set(old)-set(new))) or 'none')+'; current-only '+(', '.join(sorted(set(new)-set(old))) or 'none')+'. No invented migration or implementation rationale beyond exact source mapping.'
        if expected_groups:
            receipt={'kind':'canonical historical partial evidence link','groups':expected_groups,'sourceTestPins':'Resolve each group in group-provenance.json; exact historical/current path hashes, named test/result and recorded limits. No blanket re-execution or inferred latest SHA pass.'}
            require(all(groups[g]['pathPins'] and all(x['historical'] and x['current'] for x in groups[g]['pathPins']) for g in expected_groups),'group path pin missing for '+i)
            next_gap='Scope limit: '+curr['limitations']+'. Current linked WBS acceptance criteria remain distinct below; existing partial group is not task completion.'
        else:
            k=batch_by_id[i]; p=metadata['unlinkedPaths'][i]
            require(p and all(x['current'] for x in p),'unlinked path pin absent '+i)
            receipt={'kind':'independently reconciled formerly unlinked row, no new canonical V link','batch':k,'sourceTestPins':p,'specificProductTest':'No new general product test/acceptance claimed; batch documents bounded actual, source-only, PoC and missing tests separately.'}
            next_gap=metadata['unlinkedGaps'][i]
        entry={'feature':row['auditFeature'],'historicalMatrix':row['historical'],'historicalWbs':old,'currentWbs':new,'mappingDiffers':row['mappingDiffers'],'mappingReason':reason,
               'wbsAcceptanceStates':[{ 'id':q,'state':tasks[q]['acceptanceState'],'title':tasks[q]['title'],'criterion':wbs[q]} for q in new],
               'currentScope':curr['currentScope'],'classification':curr['classification'],'levelOfBoundedPath':curr['levelOfBoundedPath'],'adapters':curr['adapters'],'sdk':curr['sdk'],
               'documentedScopeLimit':curr['limitations'],'sourceRefs':sources,'evidence':receipt,'specificRemainingAcceptance':next_gap,
               'historicalAuditEvidenceState':row['auditEvidenceState'],'formalSupport':'not assessed by this per-ID mechanism; distinct formal 19 only'}
        result[i]=entry
    require(len(result)==107,'index loss')
    require(sum(bool(r['auditEvidenceIds']) for r in rows.values())==81,'partial historical link count changed')
    return result

def load_inputs():
    scope=read_json(ROOT/'latest-scope.json')
    manifest=read_json(ROOT/'latest-repo/plan-docs/backend-capability/current-capability-scope.json')
    metadata=read_json(ROOT/'index-inputs.json')
    groups=read_json(ROOT/'group-provenance.json')
    batches=read_json(ROOT/'batch-provenance.json')
    text=(ROOT/'latest-repo/plan-docs/backend-capability/framework-completeness-checklist-2026-12-06.md').read_text()
    criterion={}
    for match in re.finditer(r'^- \[[ x]\] \*\*([A-Z]+-\d+) .*?\*\* — (.*)$',text,re.M):
        i,txt=match.groups()
        require(i not in criterion,'duplicate WBS source '+i)
        criterion[i]=txt
    require(len(criterion)==126,'WBS criterion extraction mismatch')
    return scope,criterion,metadata,groups,batches,manifest

class IndexTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls): cls.base=load_inputs()
    def test_exact_one_to_one(self):
        result=build(*copy.deepcopy(self.base))
        self.assertEqual(len(result),107)
        self.assertEqual(sum(len(r['historicalWbs'])>0 for r in result.values()),105)
        self.assertEqual(sum(r['evidence']['kind'].startswith('independently') for r in result.values()),26)
    def corrupt(self,index,mutate):
        args=list(copy.deepcopy(self.base)); mutate(args[index])
        with self.assertRaises(ValueError): build(*args)
    def test_duplicate_id_refused(self): self.corrupt(0,lambda x:x['capabilities'].append(copy.deepcopy(x['capabilities'][0])))
    def test_missing_id_refused(self): self.corrupt(0,lambda x:x['capabilities'].pop())
    def test_unknown_task_refused(self): self.corrupt(0,lambda x:x['capabilities'][0]['currentTaskIds'].append('NOT-999'))
    def test_unknown_source_ref_refused(self):
        args=list(copy.deepcopy(self.base)); args[0]['capabilities'][0]['currentScopeReview']['sourceRefs'].append('UNKNOWN'); args[5]['rows'][0]['sourceRefs'].append('UNKNOWN')
        with self.assertRaises(ValueError): build(*args)
    def test_unknown_evidence_group_refused(self): self.corrupt(0,lambda x:x['capabilities'][0]['auditEvidenceIds'].append('V999'))
    def test_unlinked_missing_reconciliation_refused(self): self.corrupt(4,lambda x:x['identity']['ids'].pop())
    def test_missing_test_sha_refused(self): self.corrupt(3,lambda x:x['V14']['pathPins'][0].update({'historical':None}))
    def test_disposition_change_refused(self): self.corrupt(0,lambda x:x['capabilities'][0]['currentScopeReview'].update({'classification':'UNVERIFIED'}))
    def test_current_scope_map_no_promotion(self):
        result=build(*copy.deepcopy(self.base))
        self.assertEqual(result['J06']['classification'],'UNVERIFIED')
        self.assertEqual(result['G04']['classification'],'UNVERIFIED')
        self.assertEqual(result['J10']['classification'],'DOCUMENTED_PATH_NOT_COMPLETE_EXECUTION')
        self.assertTrue(all(v['formalSupport'].startswith('not assessed') for v in result.values()))

def main():
    if '--self-test' in __import__('sys').argv:
        unittest.main(argv=[__file__],verbosity=2); return
    args=load_inputs(); result=build(*args)
    out={'reviewBasis':{'commit':args[2]['latestRef'],'tree':args[2]['latestTree'],'canonicalCounts':args[0]['canonicalCounts'],'officialSupport':args[0]['officialSupportAudit'],'note':'Exact audit map, not new coverage/support, not a current full native execution.'},'byId':result}
    (ROOT/'per-id-map.json').write_text(json.dumps(out,ensure_ascii=False,indent=2)+'\n')
    fields=['id','feature','historicalWbs','currentWbs','mappingDiffers','classification','evidence','currentScope','specificRemainingAcceptance','sourceRefs']
    with (ROOT/'per-id-map.csv').open('w',newline='',encoding='utf-8-sig') as f:
        w=csv.DictWriter(f,fields);w.writeheader()
        for i,r in result.items():
            e=r['evidence'];w.writerow({'id':i,'feature':r['feature'],'historicalWbs':','.join(r['historicalWbs']),'currentWbs':','.join(r['currentWbs']),'mappingDiffers':r['mappingDiffers'],'classification':r['classification'],'evidence':','.join(e.get('groups',[e.get('batch','')])),'currentScope':r['currentScope'],'specificRemainingAcceptance':r['specificRemainingAcceptance'],'sourceRefs':','.join(r['sourceRefs'])})
    print(json.dumps({'mapped':len(result),'historicalMapped':sum(bool(r['historicalWbs']) for r in result.values()),'additionalKIds':2,'historicalPartialLinks':sum(r['evidence']['kind'].startswith('canonical') for r in result.values()),'independentlyReconciledWithoutVLinks':sum(r['evidence']['kind'].startswith('independently') for r in result.values()),'historicalEvidenceGroups':len(args[3]),'canonicalWbsDone':args[0]['canonicalCounts']['acceptedBacklogTasks'],'formalSupportTotal':args[0]['officialSupportAudit']['total'],'missingOrDuplicatedIds':0},indent=2))
if __name__=='__main__': main()
