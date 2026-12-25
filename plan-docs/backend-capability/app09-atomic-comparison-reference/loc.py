import csv,json,hashlib,ast,collections
from pathlib import Path
D=Path(__file__).parent
# Exact nonblank physical source ranges, annotations separately. No test harness/seed/oracle included as app business.
spec={
 'schema.sql':[(1,6,'schema/model')],
 'dto.py':[(1,3,'DTO common/imports'),(4,9,'owner/request DTO'),(10,22,'fixture gateway quote DTO')],
 'auth.py':[(1,7,'backend glue synthetic auth')],
 'store.py':[(1,2,'backend glue imports'),(3,3,'measurement marker'),(4,22,'backend glue transaction/error'),(23,24,'measurement markers'),(25,67,'business policy/data'),(68,68,'fixture-only late failure branch'),(69,71,'business policy/data'),(72,72,'measurement marker')],
 'app.py':[(1,1,'measurement marker'),(2,6,'backend glue'),(7,7,'fixture hook import'),(8,14,'backend glue'),(15,16,'measurement markers'),(17,19,'business orchestration'),(20,20,'fixture hook call'),(21,22,'business orchestration'),(23,24,'measurement markers'),(25,27,'fixture-only gateway route'),(28,28,'measurement marker')],
 'test_hook.py':[(1,11,'conventional fixture synchronization')],
 'seed.py':[(1,5,'fixture seed/setup')],
 'native/fixture.aip':[(1,39,'AIP declared definition')],
 'native/adapter.py':[(1,13,'trusted L4 transport glue'),(14,16,'trusted L4 quote/bundle logic'),(17,26,'trusted L4 transport/input glue'),(27,35,'trusted L4 auth/quote logic'),(36,41,'AIP fixture synchronization'),(42,43,'trusted L4 quote/bundle logic'),(44,46,'trusted L4 transport glue')]}
rows=[]
for f,spans in spec.items():
 p=D/f;lines=p.read_text().splitlines();used=[]
 for a,b,role in spans:
  assert 1<=a<=b<=len(lines),(f,a,b,len(lines));used.extend(range(a,b+1))
  rows.append({'file':f,'start_line':a,'end_line':b,'role':role,'nonblank':sum(bool(x.strip()) for x in lines[a-1:b]),'sha256':hashlib.sha256(p.read_bytes()).hexdigest()})
 assert used==list(range(1,len(lines)+1)),(f,used,len(lines))
with open(D/'loc-spans.csv','w',newline='') as f:
 w=csv.DictWriter(f,fieldnames=list(rows[0]));w.writeheader();w.writerows(rows)
tot=collections.Counter()
for r in rows:tot[r['role']]+=r['nonblank']
dto=ast.parse((D/'dto.py').read_text());decl={x.name:[y.target.id for y in x.body if isinstance(y,ast.AnnAssign)] for x in dto.body if isinstance(x,ast.ClassDef)}
count=collections.Counter(v for values in decl.values() for v in values)
duplicates={k:v-1 for k,v in count.items() if v>1}
out={'role_counts':dict(tot),'explicit_dto_fields':decl,'duplicate_explicit_field_declarations_beyond_first':duplicates,'duplicate_count_total':sum(duplicates.values()),'notes':'No generated bindings, test harness, seed or oracle counted as app business; fixture-only DTO and route separately identified. DTO repeated fields are not necessarily redundant. Native adapter field lists/maps are not explicit DTO classes; not an inferred zero equivalent duplicate count.'}
(D/'loc-summary.json').write_text(json.dumps(out,indent=2));print(json.dumps(out,indent=2))
