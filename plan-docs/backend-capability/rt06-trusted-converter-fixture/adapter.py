"""Test-only parent for narrow trusted local converter; no user API/worker/provider."""
import hashlib,json,pathlib,subprocess,sys,tempfile
MAX_INPUT=65536
MAX_FILE=65536
MAX_TOTAL=2*MAX_FILE
CHILD=pathlib.Path(__file__).with_name("converter.py").resolve()
class Refused(Exception):
    def __init__(self,code,partial=()):
        super().__init__(code)
        self.partial=tuple(partial)
def do_convert(kind,data,parent,*,timeout=3.0,per_file=MAX_FILE):
    if kind not in ("thumbnail","pdf-raster"): raise Refused("INPUT_TYPE")
    if type(data) is not bytes or not 0<len(data)<=MAX_INPUT: raise Refused("INPUT_BUDGET")
    if not 0<per_file<=MAX_FILE: raise Refused("BAD_LIMIT")
    with tempfile.TemporaryDirectory(dir=parent,prefix="conversion-") as t:
        root=pathlib.Path(t)
        def partial(): return tuple((x.name,x.stat().st_size) for x in sorted(root.iterdir()))
        try:
            proc=subprocess.run([sys.executable,"-I",str(CHILD),kind,str(root),str(per_file)],input=data,
                                stdout=subprocess.PIPE,stderr=subprocess.PIPE,timeout=timeout,check=False)
        except subprocess.TimeoutExpired:
            raise Refused("CONVERTER_TIMEOUT",partial()) from None
        if proc.returncode!=0 or len(proc.stdout)>4096: raise Refused("CONVERTER_FAILED",partial())
        try: meta=json.loads(proc.stdout)
        except ValueError: raise Refused("CONVERTER_FAILED",partial()) from None
        if meta.get("ok") is not True: raise Refused(meta.get("code","CONVERTER_FAILED"),partial())
        if meta.get("input_sha256")!=hashlib.sha256(data).hexdigest(): raise Refused("OUTPUT_CONTRACT",partial())
        outputs=meta.get("outputs")
        expected={"thumb.png"} if kind=="thumbnail" else {"page-1.png","page-2.png"}
        if not isinstance(outputs,list) or not 1<=len(outputs)<=2: raise Refused("OUTPUT_CONTRACT",partial())
        names={r["name"] for r in outputs}
        if not names<=expected or len(names)!=len(outputs) or names!={x.name for x in root.iterdir()}:
            raise Refused("OUTPUT_CONTRACT",partial())
        files={}
        for item in outputs:
            f=root/item["name"]
            with f.open("rb") as handle: raw=handle.read(per_file+1)
            if not 0<len(raw)<=per_file or len(raw)!=item["bytes"] or hashlib.sha256(raw).hexdigest()!=item["sha256"]:
                raise Refused("OUTPUT_CONTRACT",partial())
            files[item["name"]]=raw
        if sum(map(len,files.values()))>MAX_TOTAL: raise Refused("OUTPUT_BUDGET",partial())
        return meta,files
