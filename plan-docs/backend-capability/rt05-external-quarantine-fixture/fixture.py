"""Local fixture-only opt-in image bucket. No real provider, AIP, or AV integration."""
import base64
import binascii
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import uuid

MAX_BYTES=65536
MAX_ENCODED=4*((MAX_BYTES+2)//3)
MIME={"png":("image/png","PNG"),"jpg":("image/jpeg","JPEG"),"jpeg":("image/jpeg","JPEG")}
NAME=re.compile(r"[A-Za-z0-9][A-Za-z0-9_-]{0,63}\.(png|jpg|jpeg)\Z")
HANDLE=re.compile(r"[0-9a-f]{32}\Z")
SCANNER=Path(__file__).with_name("scanner.py").resolve()
class Rejected(Exception):
    pass
def require(predicate,code):
    if not predicate:
        raise Rejected(code)
def digest(data): return hashlib.sha256(data).hexdigest()
def kind(data):
    # Strictly reject recognized archives before any parser/decompressor is called.
    if data.startswith((b"PK\x03\x04",b"PK\x05\x06",b"PK\x07\x08",b"\x1f\x8b",b"7z\xbc\xaf\x27\x1c",
                        b"Rar!\x1a\x07",b"BZh",b"\xfd7zXZ\x00")) or data[257:262]==b"ustar":
        raise Rejected("ARCHIVE_UNSUPPORTED")
    if data.startswith(b"\x89PNG\r\n\x1a\n"): return "PNG"
    if data.startswith(b"\xff\xd8\xff"): return "JPEG"
    raise Rejected("UNSUPPORTED_SIGNATURE")
class Quarantine:
    def __init__(self, parent, timeout=2.0):
        self.temp=tempfile.TemporaryDirectory(dir=parent,prefix="q-")
        self.root=Path(self.temp.name)
        self.rows={}
        self.parser_starts=0
        self.timeout=timeout
    def close(self):
        self.temp.cleanup()
    @staticmethod
    def check_actor(actor):
        # Identity is supplied by a trusted test harness, not upload fields.
        require(type(actor) is str and actor in ("A","B"),"NOT_FOUND")
    def record(self,actor,handle):
        self.check_actor(actor)
        require(type(handle) is str and HANDLE.fullmatch(handle) is not None,"NOT_FOUND")
        row=self.rows.get(handle)
        require(row is not None and row["owner"]==actor,"NOT_FOUND")
        return row
    def stage(self,actor,name,declared_mime,declared_size,encoded):
        self.check_actor(actor)
        require(type(name) is str and NAME.fullmatch(name) is not None,"BAD_NAME")
        want,fmt=MIME[name.rsplit(".",1)[1]]
        require(type(declared_mime) is str and declared_mime==want,"DECLARED_MIME")
        require(type(declared_size) is int and 0<declared_size<=MAX_BYTES,"DECLARED_SIZE")
        require(type(encoded) is bytes and 0<len(encoded)<=MAX_ENCODED,"ENCODED_SIZE")
        try: data=base64.b64decode(encoded,validate=True)
        except (ValueError,binascii.Error):
            raise Rejected("BAD_ENCODING") from None
        require(base64.b64encode(data)==encoded,"BAD_ENCODING")
        require(0<len(data)<=MAX_BYTES,"ACTUAL_SIZE")
        require(len(data)==declared_size,"SIZE_MISMATCH")
        handle=uuid.uuid4().hex
        fd=os.open(self.root/handle,os.O_WRONLY|os.O_CREAT|os.O_EXCL|os.O_NOFOLLOW,0o600)
        with os.fdopen(fd,"wb") as f:
            f.write(data)
        self.rows[handle]={"owner":actor,"state":"PENDING","name":name,"declared_mime":declared_mime,
                           "size":len(data),"sha256":digest(data),"format":fmt}
        return handle
    def content(self,handle,row):
        fd=os.open(self.root/handle,os.O_RDONLY|os.O_NOFOLLOW)
        with os.fdopen(fd,"rb") as f:
            data=f.read(MAX_BYTES+1)
        require(0<len(data)<=MAX_BYTES and len(data)==row["size"] and digest(data)==row["sha256"],"STAGED_CONTENT_CHANGED")
        return data
    def scan(self,actor,handle):
        row=self.record(actor,handle)
        require(row["state"]=="PENDING","BAD_STATE")
        try:
            data=self.content(handle,row)
            detected=kind(data)
            require(detected==row["format"],"CONTENT_MIME_MISMATCH")
            self.parser_starts+=1
            try:
                p=subprocess.run([sys.executable,"-I",str(SCANNER),detected],input=data,
                                 stdout=subprocess.PIPE,stderr=subprocess.PIPE,timeout=self.timeout,check=False)
            except subprocess.TimeoutExpired:
                raise Rejected("PARSER_TIMEOUT") from None
            require(p.returncode==0 and len(p.stdout)<=1000,"PARSER_FAILED")
            try: meta=json.loads(p.stdout)
            except (ValueError,UnicodeError): raise Rejected("PARSER_FAILED") from None
            require(type(meta) is dict and meta.get("ok") is True, str(meta.get("code","PARSER_FAILED")) if type(meta) is dict else "PARSER_FAILED")
            require(meta["sha256"]==row["sha256"] and meta["actual_bytes"]==row["size"] and meta["format"]==detected,"PARSER_MISMATCH")
            row["detected_mime"]="image/png" if detected=="PNG" else "image/jpeg"
            row["width"]=meta["width"]; row["height"]=meta["height"]
            row["parser_limits"]={"as_bytes":meta["memory_limit"],"cpu_seconds":meta["cpu_limit_s"]}
            row["verdict"]="IMAGE_FORMAT_VALIDATED_ONLY"
            row["state"]="ACCEPTED"
            return dict(row)
        except (Rejected,OSError):
            row["state"]="REJECTED"
            try: (self.root/handle).unlink()
            except FileNotFoundError: pass
            raise
    def get(self,actor,handle):
        row=self.record(actor,handle)
        require(row["state"]=="ACCEPTED","NOT_FOUND")
        return self.content(handle,row)
