import copy,json,re,tempfile,unittest,hashlib
from pathlib import Path
import measure as m
ROOT=Path(__file__).resolve().parent
F=json.loads((ROOT/'frozen-inputs.json').read_text())
class MeasurementTests(unittest.TestCase):
 def test_full_inventory_independent_regex_and_exact_totals(self):
  report=m.measure()
  self.assertEqual(report['distinct_normalized_cases'],171)
  self.assertEqual(report['prior_framework_case_receipts_total'],684)
  self.assertEqual(report['new_framework_runs_here'],0)
  self.assertIsNone(report['matched_aip_rest_cases'])
  expected=sum(sum(bool(re.search(r'\S',line)) for line in (ROOT/p['path']).read_text().splitlines()) for p in F['files'])
  import csv
  with (ROOT/'source-file-inventory.csv').open() as f:rows=list(csv.DictReader(f))
  self.assertEqual(sum(int(r['nonblank_lines']) for r in rows),expected)
  self.assertEqual(len(set(r['path'] for r in rows)),len(rows))
  self.assertEqual(report['normalized']['Community']['aip_original_native_summary']['required_named_groups'],15)
  self.assertEqual(report['normalized']['Community']['aip_original_native_summary']['extra_records'][-1]['status'],'INFO')
 def test_line_count_comments_and_nonblank(self):
  self.assertEqual(m.line_counts('# comment\n\nmeaning\n',[(1,2,'backend_glue'),(3,3,'mixed_policy_data_handler')]),
                   {'backend_glue':1,'mixed_policy_data_handler':1})
 def test_line_ranges_fail(self):
  for ranges in [[(1,1,'backend_glue')],[(1,2,'backend_glue'),(2,2,'data_model_schema')],[(1,3,'backend_glue')],[(1,2,'wrong')]]:
   with self.subTest(ranges=ranges),self.assertRaises(ValueError):m.line_counts('x\ny\n',ranges)
 def test_hash_and_path_refusal(self):
  with tempfile.TemporaryDirectory() as td:
   root=Path(td);p=root/'one';b=b'abc\n';p.write_bytes(b)
   meta={'path':'one','sha256':m.digest(b),'git_blob':m.blob(b),'physical_lines':1}
   self.assertEqual(m.verify(meta,root),'abc\n')
   p.write_bytes(b'changed\n')
   with self.assertRaises(ValueError):m.verify(meta,root)
   meta['path']='../outside'
   with self.assertRaises(ValueError):m.verify(meta,root)
 def test_case_manifest_missing_duplicate_unknown_and_wrong_count(self):
  cases=json.loads((ROOT/F['workloads']['SaaS']['path']).read_text())['cases']
  self.assertEqual(len(m.validate_cases(cases,'SaaS')),19)
  for bad in [cases[:-1],cases+[cases[0]],cases[:-1]+[cases[0]],[
   {**c,'source':'unknown'} if i==0 else c for i,c in enumerate(cases)]]:
   with self.assertRaises(ValueError):m.validate_cases(bad,'SaaS')
  broken=copy.deepcopy(cases);del broken[0]['effect']
  with self.assertRaises(ValueError):m.validate_cases(broken,'SaaS')
 def test_log_omission_duplicate_reordered_unknown_missing_state_failure(self):
  ids=['a','b'];good='PASS a http+body+full-state\nPASS b http+body+full-state\nOK\n'
  self.assertEqual(m.validate_log(good,ids),2)
  for bad in ['PASS a http+body+full-state\nOK\n',good.replace('PASS a','PASS b'),good.replace('PASS a','PASS x'),good.replace('PASS a http+body+full-state','PASS a only-http'),good.replace('OK','FAILED'),good.replace('OK','PASS c http+body+full-state\nOK'),good.replace('PASS a','PASS b',1).replace('PASS b http+body+full-state\nOK','PASS a http+body+full-state\nOK')]:
   with self.subTest(bad=bad),self.assertRaises(ValueError):m.validate_log(bad,ids)
  self.assertEqual(m.validate_log(good.replace('OK','PASS extra + real fault\nOK'),ids,['extra']),2)
 def test_native_group_receipt_excludes_info_and_refuses_missing_result(self):
  d=json.loads((ROOT/F['aip_native_evidence']['Community']['results']['path']).read_text())
  self.assertEqual(m.native_summary('Community',d)['required_named_groups'],15)
  d['results']=[x for x in d['results'] if x['name']!='draft-visibility-author-only']
  with self.assertRaises(ValueError):m.native_summary('Community',d)
 def test_dto_actual_repeat_count_by_resource(self):
  text='class A:\n x:int\n y:int\nclass B:\n x:str\n z:int\nclass C:\n x:int\n'
  d,n=m.dto_repeat(text,{'one':['A','B'],'other':['C']})
  self.assertEqual(d,{'one':{'x':1},'other':{}});self.assertEqual(n,1)
  with self.assertRaises(ValueError):m.dto_repeat(text,{'one':['D']})
if __name__=='__main__':unittest.main(verbosity=2)
