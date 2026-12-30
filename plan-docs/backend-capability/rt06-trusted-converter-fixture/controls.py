import hashlib,io,json,pathlib,tempfile,unittest
from PIL import Image
from pypdf import PdfReader
from synth import png,pdf
from adapter import do_convert,Refused
ROOT=pathlib.Path.cwd()
def printj(d): print(json.dumps(d,sort_keys=True),flush=True)
def pixel_distance(a,b): return max(abs(x-y) for x,y in zip(a,b))
def oracle_thumb(data):
    with Image.open(io.BytesIO(data)) as im:
        assert im.format=="PNG" and im.size==(48,32) and im.mode=="RGB"
        samples=[((6,6),(255,0,0)),((41,6),(0,255,0)),((6,25),(0,0,255)),((41,25),(255,255,255))]
        for pos,col in samples: assert pixel_distance(im.getpixel(pos),col)<=2,(pos,im.getpixel(pos),col)
        return [{"position":pos,"pixel":im.getpixel(pos)} for pos,col in samples]
def oracle_pdf(source,outputs):
    independent=PdfReader(io.BytesIO(source))
    assert len(independent.pages)==2
    extracted=[p.extract_text().strip() for p in independent.pages]
    assert extracted==["Synthetic page 1","Synthetic page 2"],extracted
    assert set(outputs)=={"page-1.png","page-2.png"}
    samples=[]
    for i,name in enumerate(("page-1.png","page-2.png")):
        with Image.open(io.BytesIO(outputs[name])) as im:
            assert im.format=="PNG" and im.size==(200,100) and im.mode=="RGB"
            assert im.getpixel((40,70))==((255,0,0) if i==0 else (0,0,255))
            assert im.getpixel((150,80))==(255,255,255)
            # Text was rendered too: check actual dark foreground pixels in expected text rectangle.
            dark=sum(1 for y in range(5,22) for x in range(10,120) if max(im.getpixel((x,y)))<100)
            assert dark>30,dark
            samples.append({"name":name,"shape":[200,100],"color":im.getpixel((40,70)),"dark_text_pixels":dark})
    return {"pages":len(independent.pages),"extracted_text":extracted,"samples":samples}
class ConversionTests(unittest.TestCase):
    def setUp(self):
        self.tmp=tempfile.TemporaryDirectory(dir=ROOT,prefix="control-")
        self.parent=pathlib.Path(self.tmp.name)
    def tearDown(self):
        self.assertFalse(list(self.parent.iterdir())) # actual partial and complete outputs auto-removed
        self.tmp.cleanup()
    def convert(self,kind,data,**kwargs):
        result,files=do_convert(kind,data,self.parent,**kwargs)
        self.assertEqual(result["limits"],{"as_bytes":512*1024*1024,"cpu_seconds":2,"file_bytes":65536})
        return result,files
    def deny(self,kind,data,code,**kwargs):
        with self.assertRaises(Refused) as c: do_convert(kind,data,self.parent,**kwargs)
        self.assertEqual(str(c.exception),code)
        self.assertFalse(list(self.parent.iterdir()))
        printj({"event":"refusal","test":self._testMethodName,"code":str(c.exception),"partial":c.exception.partial,"cleanup":True})
        return c.exception
    def test_actual_thumbnail_and_pixel_oracle(self):
        orig=png()
        meta,files=self.convert("thumbnail",orig)
        samples=oracle_thumb(files["thumb.png"])
        (ROOT/"evidence"/"original.png").write_bytes(orig)
        (ROOT/"evidence"/"thumb.png").write_bytes(files["thumb.png"])
        printj({"event":"thumbnail","meta":meta,"oracle":samples})
    def test_actual_two_page_pdf_raster_independent_oracle(self):
        orig=pdf()
        meta,files=self.convert("pdf-raster",orig)
        oracle=oracle_pdf(orig,files)
        (ROOT/"evidence"/"original.pdf").write_bytes(orig)
        for name,raw in files.items(): (ROOT/"evidence"/name).write_bytes(raw)
        printj({"event":"pdf","meta":meta,"oracle":oracle})
    def test_input_types_and_bytes(self):
        self.deny("thumbnail",b"ordinary tiny text","INPUT_TYPE")
        self.deny("pdf-raster",png(),"INPUT_TYPE")
        self.deny("thumbnail",b"X"*65537,"INPUT_BUDGET")
    def test_page_count_and_dimensions(self):
        self.deny("pdf-raster",pdf(pages=3),"PAGE_BUDGET")
        self.deny("pdf-raster",pdf(pages=1,size=(300,100)),"PAGE_DIMENSION")
    def test_image_dimension_predecode(self):
        self.deny("thumbnail",png((129,64)),"IMAGE_BUDGET")
    def test_malformed_tiny_inputs(self):
        self.deny("thumbnail",b"\x89PNG\r\n\x1a\n"+b"tiny","CONVERTER_REFUSED")
        self.deny("pdf-raster",b"%PDF-1.4\nnot-a-real-pdf","CONVERTER_REFUSED")
    def test_actual_child_timeout(self):
        self.deny("pdf-raster",pdf(), "CONVERTER_TIMEOUT",timeout=.001)
    def test_real_child_file_cap_cleanup(self):
        # Tiny actual file-size OS cap on ordinary genuine image output.
        e=self.deny("thumbnail",png(),"CONVERTER_REFUSED",per_file=32)
        self.assertTrue(e.partial and all(n<=32 for _,n in e.partial))
if __name__=="__main__": unittest.main(verbosity=2)
