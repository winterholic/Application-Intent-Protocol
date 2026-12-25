import zipfile,json,csv,io,hashlib
with zipfile.ZipFile('RT07-large-native-staged.zip') as z:
 src=list(csv.DictReader(io.StringIO(z.read('large.csv').decode('utf-8'),newline=''))); assert len(src)==20000
with zipfile.ZipFile('RT07-large-checkpoint-0800.zip') as z:
 d=json.loads(z.read('db-0800.json')); checkpoint=json.loads(z.read('checkpoint-0800.json')); w=[json.loads(x) for x in z.read('batches-prefix.jsonl').splitlines()]
assert checkpoint['batches']==800 and checkpoint['committedRows']==16000
assert len(w)==len(d['receipts'])==800 and len(d['rows'])==16001
assert d['audit']==[] and d['members']==[{'id':1},{'id':2}]
assert d['rows'][0]=={'id':1,'code':'row00000','title':'foreign owner seed','owner_id':2,'quantity':9}
expected={r['code']:{'code':r['code'],'title':r['title'],'quantity':int(r['quantity']),'owner_id':1} for r in src[:16000]}
actual={r['code']:{k:v for k,v in r.items() if k!='id'} for r in d['rows'][1:]}; assert actual==expected
ri={r['key']:r for r in d['receipts']}; actual_ids={r['code']:r['id'] for r in d['rows'][1:]}; seen=set();
for i,line in enumerate(w):
 k=f'large-{i:04d}'; batch=src[i*20:(i+1)*20]; req={'atomic':[{'create':'Entry','values':{'code':r['code'],'owner':'1','quantity':int(r['quantity']),'title':r['title']}} for r in batch]}; body={'key':k,'request':req}; hashv=hashlib.sha256(json.dumps(body,ensure_ascii=False,separators=(',',':'),sort_keys=True).encode()).hexdigest(); assert line['index']==i and line['key']==k and line['requestSha256']==hashv and line['http']==200 and line['retryAfter'] is None and line['response']['ok'] is True
 rec=ri[k];assert json.loads(rec['request'])==req and rec['result']==line['response'] and rec['principal']=='actor:1:ids:decimal-string-v13'; ids=[int(x['id']) for x in line['response']['created']]; assert ids==[actual_ids[r['code']] for r in batch] and not seen.intersection(ids);seen.update(ids)
assert len(seen)==16000 and checkpoint['guard']['workspaceFree']>=3*1024**3 and checkpoint['counts']['rate'][0]['used']<=600
print('PASS 20,000 staged input rows; durable checkpoint 16,000 exact SQL rows, 800 HTTP responses, 800 exact source request hashes and database receipts, 16,000 created IDs, one unchanged foreign seed, two members, audit empty, rate/disk guard')
