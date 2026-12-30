import base64,gzip,hashlib,io,json,os,pathlib,tempfile,unittest,zipfile,zlib
from unittest.mock import patch
import fixture
from PIL import Image
from fixture import Quarantine,Rejected,MAX_BYTES,MAX_ENCODED

def b64(data): return base64.b64encode(data)
def image(fmt,size=(8,8)):
    f=io.BytesIO()
    Image.new("RGB",size,(18,52,101)).save(f,format=fmt)
    return f.getvalue()
PNG=image("PNG")
JPEG=image("JPEG")
class QuarantineControls(unittest.TestCase):
    def setUp(self):
        self.shared=tempfile.TemporaryDirectory(dir=pathlib.Path.cwd(),prefix="control-")
        self.q=Quarantine(self.shared.name)
    def tearDown(self):
        self.q.close()
        self.assertFalse(self.q.root.exists())
        self.shared.cleanup()
    def stage(self,data=PNG,name="photo.png",mime="image/png",owner="A",n=None,encoded=None):
        return self.q.stage(owner,name,mime,len(data) if n is None else n,b64(data) if encoded is None else encoded)
    def rejects(self,call,code):
        with self.assertRaises(Rejected) as caught: call()
        self.assertEqual(str(caught.exception),code)
        print(json.dumps({"event":"refusal","test":self._testMethodName,"code":str(caught.exception)}),flush=True)
    def reject_staged(self,data,code,name="photo.png",mime="image/png",starts=None):
        h=self.stage(data,name,mime)
        self.assertTrue((self.q.root/h).is_file())
        prior=self.q.parser_starts
        self.rejects(lambda:self.q.scan("A",h),code)
        if starts is not None: self.assertEqual(self.q.parser_starts-prior,starts)
        self.assertEqual(self.q.rows[h]["state"],"REJECTED")
        self.assertFalse((self.q.root/h).exists())
        self.rejects(lambda:self.q.get("A",h),"NOT_FOUND")
        print(json.dumps({"event":"staged_rejection","test":self._testMethodName,"expected":code,
                          "parser_starts_delta":self.q.parser_starts-prior,"file_removed":not (self.q.root/h).exists()}),flush=True)
    def test_good_png_and_jpeg_real_decoder(self):
        for data,name,mime in [(PNG,"avatar.png","image/png"),(JPEG,"avatar.jpg","image/jpeg")]:
            with self.subTest(name=name):
                handle=self.stage(data,name,mime)
                self.assertEqual(len(handle),32)
                self.assertNotIn(name,handle)
                self.rejects(lambda:self.q.get("A",handle),"NOT_FOUND")
                result=self.q.scan("A",handle)
                self.assertEqual(result["state"],"ACCEPTED")
                self.assertEqual(result["declared_mime"],mime)
                self.assertEqual(result["detected_mime"],mime)
                self.assertEqual(result["verdict"],"IMAGE_FORMAT_VALIDATED_ONLY")
                self.assertEqual((result["width"],result["height"]),(8,8))
                self.assertEqual(result["sha256"],hashlib.sha256(data).hexdigest())
                self.assertEqual(result["parser_limits"],{"as_bytes":256*1024*1024,"cpu_seconds":1})
                self.assertEqual(self.q.get("A",handle),data)
                print(json.dumps({"event":"accepted","name":name,"metadata":result}),flush=True)
        self.assertEqual(self.q.parser_starts,2)
    def test_forged_extension_claim_and_signature(self):
        self.rejects(lambda:self.stage(PNG,name="photo.jpg"),"DECLARED_MIME")
        self.rejects(lambda:self.stage(PNG,mime="image/jpeg"),"DECLARED_MIME")
        self.reject_staged(PNG,"CONTENT_MIME_MISMATCH","photo.jpg","image/jpeg",starts=0)
        self.reject_staged(JPEG,"CONTENT_MIME_MISMATCH",starts=0)
        self.reject_staged(b"ordinary text fixture","UNSUPPORTED_SIGNATURE",starts=0)
    def test_paths_and_metadata(self):
        for bad in ("../photo.png","a/b.png","..\\photo.png","/photo.png","C:\\photo.png",
                    "%2e%2e.png","a..png","\0photo.png",".hidden.png","photo.PNG","x"*65+".png","photo.png.exe"):
            with self.subTest(bad=repr(bad)):
                self.rejects(lambda:self.stage(name=bad),"BAD_NAME")
        for bad in ("image/png; charset=utf-8","image//png"," image/png","application/octet-stream"):
            self.rejects(lambda:self.stage(mime=bad),"DECLARED_MIME")
        self.assertFalse(list(self.q.root.iterdir()))
    def test_encoded_actual_declared_size_and_canonical_base64(self):
        self.rejects(lambda:self.stage(n=True),"DECLARED_SIZE")
        self.rejects(lambda:self.stage(n=MAX_BYTES+1),"DECLARED_SIZE")
        self.rejects(lambda:self.stage(encoded=b"A"*(MAX_ENCODED+4)),"ENCODED_SIZE")
        # 65537 real bytes decode from the same permitted encoded envelope length as a 65536-byte maximum.
        data=b"X"*(MAX_BYTES+1)
        self.assertEqual(len(b64(data)),MAX_ENCODED)
        self.rejects(lambda:self.stage(data,n=MAX_BYTES),"ACTUAL_SIZE")
        self.rejects(lambda:self.stage(n=len(PNG)+1),"SIZE_MISMATCH")
        self.rejects(lambda:self.stage(encoded=b64(PNG)+b"\n"),"BAD_ENCODING")
        self.rejects(lambda:self.stage(encoded=b"Zh==",n=1),"BAD_ENCODING")  # noncanonical unused pad bits
        self.assertFalse(list(self.q.root.iterdir()))
    def test_exact_byte_and_pixel_boundary(self):
        h=self.stage(b"X"*MAX_BYTES)
        self.assertEqual(self.q.rows[h]["size"],MAX_BYTES)
        self.assertEqual(len(b64(b"X"*MAX_BYTES)),MAX_ENCODED)
        self.rejects(lambda:self.q.scan("A",h),"UNSUPPORTED_SIGNATURE")
        self.assertFalse((self.q.root/h).exists())
        for fmt,name,mime in (("PNG","edge.png","image/png"),("JPEG","edge.jpg","image/jpeg")):
            h=self.stage(image(fmt,(64,64)),name,mime)
            m=self.q.scan("A",h)
            self.assertEqual((m["width"],m["height"]),(64,64))
            print(json.dumps({"event":"accepted_boundary","name":name,"metadata":m}),flush=True)
    def test_archive_policy_rejects_before_any_decompressor(self):
        # Actual harmless empty ZIP and small gzip fixture; no archive bomb or malicious content generated.
        f=io.BytesIO()
        with zipfile.ZipFile(f,"w"): pass
        for data in (f.getvalue(),gzip.compress(b"small benign text")):
            self.reject_staged(data,"ARCHIVE_UNSUPPORTED",starts=0)
    def test_bounded_image_dimensions_and_malformed_content(self):
        # Benign 65x65 and 80x80 images only: both above conservative fixture dimensions.
        self.reject_staged(image("PNG",(65,65)),"PIXEL_BUDGET",starts=1)
        self.reject_staged(image("JPEG",(80,80)),"PIXEL_BUDGET","photo.jpg","image/jpeg",starts=1)
        self.reject_staged(PNG[:-3],"BAD_CONTAINER",starts=1)
        self.reject_staged(JPEG[:-2],"BAD_CONTAINER","photo.jpg","image/jpeg",starts=1)
        self.reject_staged(PNG+b"ordinary trailing text","BAD_CONTAINER",starts=1)
    def test_actual_decoder_refuses_tiny_bad_image(self):
        # Keep valid chunk structure and CRC; a bounded tiny malformed compressed
        # image stream reaches the actual decoder, not an archive or bomb.
        def chunk(kind,data):
            return len(data).to_bytes(4,"big")+kind+data+zlib.crc32(kind+data).to_bytes(4,"big")
        malformed=PNG[:33]+chunk(b"IDAT",b"not-zlib")+chunk(b"IEND",b"")
        self.reject_staged(malformed,"PARSER_REJECT",starts=1)
    def test_metadata_opt_in_limit(self):
        from PIL.PngImagePlugin import PngInfo
        info=PngInfo();info.add_text("note","benign metadata")
        f=io.BytesIO();Image.new("RGB",(8,8)).save(f,format="PNG",pnginfo=info)
        self.reject_staged(f.getvalue(),"METADATA_OR_FORMAT_UNSUPPORTED",starts=1)
    def test_owner_foreign_and_opaque_handle(self):
        h=self.stage()
        self.rejects(lambda:self.stage(owner="anonymous"),"NOT_FOUND")
        for actor in ("B","anonymous"):
            self.rejects(lambda:self.q.scan(actor,h),"NOT_FOUND")
            self.rejects(lambda:self.q.get(actor,h),"NOT_FOUND")
        self.assertEqual(self.q.parser_starts,0)
        self.rejects(lambda:self.q.get("A","../"+h),"NOT_FOUND")
        self.rejects(lambda:self.q.scan("A","/" + h),"NOT_FOUND")
        self.rejects(lambda:self.q.get("A",h),"NOT_FOUND")
        self.q.scan("A",h)
        self.rejects(lambda:self.q.get("B",h),"NOT_FOUND")
        self.rejects(lambda:self.q.scan("B",h),"NOT_FOUND")
        self.assertEqual(self.q.get("A",h),PNG)
        self.assertEqual(self.q.parser_starts,1)
    def test_staging_change_refuses_and_cleans(self):
        h=self.stage()
        # Deliberate harmless local fixture staging substitution, not a production race.
        (self.q.root/h).write_bytes(JPEG)
        self.rejects(lambda:self.q.scan("A",h),"STAGED_CONTENT_CHANGED")
        self.assertEqual(self.q.parser_starts,0)
        self.assertFalse((self.q.root/h).exists())
    def test_real_scanner_child_nonzero_failure(self):
        # Actual Python process fails opening absent local validator script.
        # No invented scanner verdict and no provider.
        with patch.object(fixture,"SCANNER",pathlib.Path(self.shared.name)/"absent.py"):
            self.reject_staged(PNG,"PARSER_FAILED",starts=1)
    def test_real_parser_timeout_fails_closed(self):
        self.q.timeout=0.001
        self.reject_staged(PNG,"PARSER_TIMEOUT",starts=1)
if __name__=="__main__":
    unittest.main(verbosity=2)
