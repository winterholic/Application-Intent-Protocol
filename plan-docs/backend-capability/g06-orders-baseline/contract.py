"""Independent normalized Orders target-a sequence and full-state oracle."""
import copy,json,hashlib
from pathlib import Path
PINS={"basis":"3af20bff90e8e179f794501f7a6ae7682d868e06","orders.target.aip":"280393b7c988a3a7f2439df29c4d7cb789f80c99","scenario.target-a.ts":"d0bddb0612c70ab89703dbba05147763233f53b8","seed.sql":"7348f2634f2855421dda5a98a338c34f7c1846e7"}
def seed():
    return {"members":[dict(id=1,name="Olga"),dict(id=2,name="Pavel")],"products":[dict(id=i,sku=s,stock=n,price=p) for i,s,n,p in [(1,"A",10,200),(2,"B",5,50),(3,"C",5,10),(4,"D",3,10),(5,"E",4,10),(6,"F",4,10),(7,"G",4,10)]],"orders":[],"lines":[],"receipts":[]}
def order(owner,total,placed=True):return dict(create="Order",values=dict(owner=owner,total=total,placed=placed))
def line(product,qty,unitPrice,ref=0):return dict(create="OrderLine",values=dict(product=product,qty=qty,unitPrice=unitPrice),refs={"order":{"created":ref}})
def take(product,qty):return dict(apply="Product.take",target={"ids":[product]},input={"qty":qty})
def digest(b):return hashlib.sha256(json.dumps(b,sort_keys=True,separators=(",",":")).encode()).hexdigest()
def cases():
    out=[]
    def add(id,src,actor,method,path,status,response,e=None,**kw):out.append(dict(id=id,source=src,actor=actor,method=method,path=path,status=status,body=response,effect=e,**kw))
    def read(id,src,actor,path,body):add(id,src,actor,"GET",path,200,body)
    def fail(id,src,key,ops,status,code,actor="olga"):add(id,src,actor,"POST","/bundle",status,{"detail":{"code":code}},key=key,json={"atomic":ops})
    def success(id,src,key,ops,oid,total,lines,stocks,actor="olga"):
        created=[dict(resource="Order",id=oid)]+[dict(resource="OrderLine",id=l["id"]) for l in lines]
        resp=dict(created=created,replayed=False); b={"atomic":ops}
        add(id,src,actor,"POST","/bundle",200,resp,dict(order=dict(id=oid,owner=1 if actor=="olga" else 2,total=total,placed=1),lines=lines,stocks=stocks,receipt=dict(actor=1 if actor=="olga" else 2,key=key,request_digest=digest(b),result=json.dumps(resp,sort_keys=True))),key=key,json=b)
    success("atomic-lines-and-take","A1","tgt-a1",[order(1,700),line(1,3,200),line(2,2,50),take(1,3),take(2,2)],1,700,
            [dict(id=1,order=1,product=1,qty=3,unitPrice=200),dict(id=2,order=1,product=2,qty=2,unitPrice=50)],{"1":7,"2":3})
    fail("insufficient-rollback","A2","tgt-a2",[order(1,1),line(1,1,200),line(2,100,50),take(1,1),take(2,100)],409,"INVALID_STATE")
    fail("missing-product-no-orphan","A3","tgt-a3",[order(1,1),line(9999,1,1)],404,"MISSING_TARGET")
    ops=[order(1,10),line(3,1,10),take(3,1)]
    success("first-idempotent","A4","tgt-a4",ops,2,10,[dict(id=3,order=2,product=3,qty=1,unitPrice=10)],{"3":4})
    add("exact-replay","A4","olga","POST","/bundle",200,dict(created=[dict(resource="Order",id=2),dict(resource="OrderLine",id=3)],replayed=True),key="tgt-a4",json={"atomic":ops})
    fail("same-key-different-body","A4","tgt-a4",[take(3,2)],409,"KEY_CONFLICT")
    for key,qty,status,code in [("zero",0,422,"INVALID"),("big",5000,422,"INVALID"),("over",4,409,"INVALID_STATE"),("negative",-1,422,"INVALID")]:
        fail("input-"+key,"A5","tgt-a5-"+key,[take(4,qty)],status,code)
    fail("missing-input","A5","tgt-a5-missing",[dict(apply="Product.take",target={"ids":[4]})],422,"INVALID")
    fail("unit-price-forgery","A6","tgt-a6-unit",[order(1,1),line(1,1,1)],403,"FORBIDDEN")
    success("client-total-defect-reproduced","A6","tgt-a6-total",[order(1,1),line(1,1,200)],3,1,[dict(id=4,order=3,product=1,qty=1,unitPrice=200)],{})
    read("owner-orders","local-authority","olga","/orders",[dict(id=1,total=700,placed=1),dict(id=2,total=10,placed=1),dict(id=3,total=1,placed=1)])
    read("foreign-orders","local-authority","pavel","/orders",[])
    read("foreign-lines","local-authority","pavel","/lines?order=1",[])
    read("owner-lines","local-authority","olga","/lines?order=1",[dict(id=1,product=1,qty=3,unitPrice=200),dict(id=2,product=2,qty=2,unitPrice=50)])
    fail("forged-owner","local-authority","forge-owner",[order(1,10)],403,"FORBIDDEN",actor="pavel")
    fail("bad-ref","local-ref","wrong-ref",[order(1,10),line(3,1,10,ref=1)],422,"INVALID")
    fail("anonymous-take","local-authority","anon-take",[take(1,1)],401,"UNAUTHENTICATED",actor=None)
    read("product-stock-final","local-authority","pavel","/products",[dict(id=i,sku=s,stock=n,price=p) for i,s,n,p in [(1,"A",7,200),(2,"B",3,50),(3,"C",4,10),(4,"D",3,10),(5,"E",4,10),(6,"F",4,10),(7,"G",4,10)]])
    return out
CASES=cases();IDS=tuple(c["id"] for c in CASES)
def effect(state,e):
    s=copy.deepcopy(state)
    if e:
        s["orders"].append(e["order"]);s["lines"].extend(e["lines"])
        for p in s["products"]:
            if str(p["id"]) in e["stocks"]:p["stock"]=e["stocks"][str(p["id"])]
        s["receipts"].append(e["receipt"])
    return s
def run(request,oracle,selected=CASES):
    assert tuple(c["id"] for c in selected)==IDS and len(set(IDS))==len(IDS),"wrong corpus"
    exp=seed();assert oracle()==exp,"seed differs"
    for c in selected:
        status,body=request(c);exp=effect(exp,c["effect"])
        assert status==c["status"],(c["id"],status,c["status"],body)
        assert body==c["body"],(c["id"],body,c["body"])
        assert oracle()==exp,(c["id"],"DB state differs")
        print("PASS",c["id"],"http+body+full-state",flush=True)
    return IDS
if __name__=="__main__":
    Path(__file__).with_name("cases.json").write_text(json.dumps({"pins":PINS,"cases":CASES},indent=2));print(len(CASES))
