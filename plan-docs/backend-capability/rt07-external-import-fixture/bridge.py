"""Synthetic bounded trusted importer, no network or Excel process in parser."""
import csv,io,re,zipfile
from pathlib import Path
from dataclasses import dataclass
import openpyxl
from openpyxl.utils.cell import coordinate_from_string,column_index_from_string
from xml.etree import ElementTree as ET
MAX_BYTES=4*1024*1024; MAX_ROWS=20000; MAX_COLS=3; MAX_FIELD=4096
MAX_ZIP_ENTRIES=16; MAX_ZIP_EXPANDED=8*1024*1024; MAX_ZIP_ENTRY=4*1024*1024
HEADER=('code','title','quantity')
ALLOW={'[Content_Types].xml','_rels/.rels','docProps/core.xml','docProps/app.xml','xl/theme/theme1.xml','xl/worksheets/sheet1.xml','xl/styles.xml','xl/workbook.xml','xl/_rels/workbook.xml.rels'}
class InputError(Exception):pass
@dataclass(frozen=True)
class Row:
 number:int;code:str;title:str;quantity:int
def checked_file(path):
 p=Path(path)
 if not p.is_file() or p.is_symlink() or p.stat().st_size>MAX_BYTES:raise InputError('file_size_or_kind')
 return p
def typed(number,values,formula=False):
 if formula:return {'row':number,'error':'formula_cell'}
 if len(values)!=3:return {'row':number,'error':'column_count'}
 code,title,qty=values
 if not isinstance(code,str) or not re.fullmatch(r'[A-Za-z0-9_-]{1,24}',code):return {'row':number,'error':'code'}
 if not isinstance(title,str) or not 1<=len(title)<=100 or any(ord(c)<32 and c not in '\t\r\n' for c in title):return {'row':number,'error':'title'}
 if type(qty)==str and re.fullmatch(r'0|[1-9][0-9]{0,3}',qty):qty=int(qty)
 if type(qty) is not int or not 0<=qty<=1000:return {'row':number,'error':'quantity'}
 return Row(number,code,title,qty)
def csv_rows(path):
 p=checked_file(path);csv.field_size_limit(MAX_FIELD)
 try:
  with p.open('r',encoding='utf-8',errors='strict',newline='') as f:
   r=csv.reader(f,strict=True)
   if tuple(next(r,[]))!=HEADER:raise InputError('header')
   for n,row in enumerate(r,2):
    if n>MAX_ROWS+1:raise InputError('row_limit')
    yield typed(n,row)
 except (UnicodeError,csv.Error) as e:raise InputError('csv_encoding_or_syntax') from e
def preflight_xlsx(path):
 p=checked_file(path)
 try:
  with zipfile.ZipFile(p) as z:
   infos=z.infolist();names=[x.filename for x in infos]
   if len(infos)>MAX_ZIP_ENTRIES or len(names)!=len(set(names)) or set(names)!=ALLOW:raise InputError('zip_members')
   if any(x.flag_bits&1 or x.file_size>MAX_ZIP_ENTRY or x.is_dir() for x in infos) or sum(x.file_size for x in infos)>MAX_ZIP_EXPANDED:raise InputError('zip_expanded_limit')
   for x in infos:
    with z.open(x) as f:b=f.read(MAX_ZIP_ENTRY+1)
    if len(b)!=x.file_size or len(b)>MAX_ZIP_ENTRY:raise InputError('zip_size')
    try:b.decode('utf-8',errors='strict')
    except UnicodeError as e:raise InputError('xml_encoding') from e
    if b'\x00' in b or b'<!DOCTYPE' in b.upper() or b'<!ENTITY' in b.upper():raise InputError('xml_dtd_or_encoding')
    if x.filename.endswith('.rels'):
     root=ET.fromstring(b)
     if any(e.get('TargetMode','').lower()=='external' for e in root):raise InputError('external_relationship')
    if x.filename=='xl/worksheets/sheet1.xml':
     lastrow=0
     for ev,e in ET.iterparse(io.BytesIO(b),events=('start','end')):
      tag=e.tag.rsplit('}',1)[-1]
      if ev=='start' and tag=='row':
       raw=e.get('r','')
       if not raw.isdecimal():raise InputError('row_coordinate')
       row=int(raw)
       if not lastrow<row<=MAX_ROWS+1:raise InputError('row_limit')
       lastrow=row
      if ev=='start' and tag=='c':
       coord=e.get('r','')
       if not re.fullmatch(r'[A-Z]{1,3}[1-9][0-9]{0,5}',coord):raise InputError('cell_coordinate')
       col,r=coordinate_from_string(coord)
       if column_index_from_string(col)>MAX_COLS or r!=lastrow:raise InputError('column_or_row_limit')
      if ev=='end':e.clear()
 except (zipfile.BadZipFile,ValueError,ET.ParseError) as e:raise InputError('xlsx_format') from e
 return p
def xlsx_rows(path):
 p=preflight_xlsx(path);wb=openpyxl.load_workbook(p,read_only=True,data_only=False,keep_links=False)
 try:
  if wb.sheetnames!=['Import']:raise InputError('sheet')
  ws=wb['Import'];ws.reset_dimensions();it=ws.iter_rows();first=next(it,())
  if tuple(c.value for c in first)!=HEADER:raise InputError('header')
  for n,cells in enumerate(it,2):
   if n>MAX_ROWS+1:raise InputError('row_limit')
   vals=[c.value for c in cells]
   if any(isinstance(v,str) and len(v)>MAX_FIELD for v in vals):yield {'row':n,'error':'cell_length'};continue
   yield typed(n,vals,any(c.data_type=='f' for c in cells))
 finally:wb.close()
def prevalidate(path):
 reader=xlsx_rows if str(path).endswith('.xlsx') else csv_rows;valid=[];errors=[]
 for row in reader(path):(valid if isinstance(row,Row) else errors).append(row)
 return valid,errors
def neutralize(text):
 if not isinstance(text,str):return text
 return "'"+text if text and (ord(text[0])<32 or text.lstrip().startswith(('=','+','-','@'))) else text
def export_csv(path,rows):
 with Path(path).open('w',encoding='utf-8',newline='') as f:
  w=csv.writer(f,quoting=csv.QUOTE_ALL);w.writerow(HEADER)
  for r in rows:w.writerow((neutralize(r.code),neutralize(r.title),r.quantity))
def export_xlsx(path,rows):
 wb=openpyxl.Workbook(write_only=True);ws=wb.create_sheet('Import');ws.append(HEADER)
 for r in rows:
  cells=[]
  for v in (r.code,r.title,r.quantity):
   c=openpyxl.cell.WriteOnlyCell(ws,value=v)
   if isinstance(v,str):c.data_type='s'
   cells.append(c)
  ws.append(cells)
 wb.save(path)
def op(row,owner):
 return {'create':'Entry','values':{'owner':str(owner),'code':row.code,'title':row.title,'quantity':row.quantity}}
