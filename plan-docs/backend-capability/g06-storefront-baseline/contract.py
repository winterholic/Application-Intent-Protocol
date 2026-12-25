"""Independent normalized local storefront business fixture; never real payment."""
import copy,json,hashlib
from pathlib import Path
PINS={"basis":"3af20bff90e8e179f794501f7a6ae7682d868e06","storefront.aip":"4b96eeaa5703dcc7210e8a8f664cda7eb82908d4","scenario.ts":"c41dfcf091fa7e8acdc92ffccdc27e07f2152468","seed.sql":"215edca9cedc96d1befcb3dd35f794078f6cf802","extensions/storefront.mjs":"6a534a191e6d1548066a2922331458e100d9329c"}
ACTORS={"olga":1,"pavel":2,"sam":3,"gate":4}
def seed():
    return {"members":[dict(id=i,name=n,role=r) for i,n,r in [(1,"Olga","CUSTOMER"),(2,"Pavel","CUSTOMER"),(3,"Sam","STAFF"),(4,"Gate","GATEWAY")]],
        "products":[dict(id=i,sku=s,stock=n,price=p,cost=c) for i,s,n,p,c in [(1,"A",10,200,120),(2,"B",5,50,30),(3,"C",4,10,6),(4,"D",4,10,6),(5,"E",6,100,60),(6,"F",6,100,60),(7,"G",2,0,0)]],"orders":[],"lines":[],"payments":[],"receipts":[]}
def slots(owner,items):
    d={"owner":owner}
    for i in range(1,4):d.update({f"product{i}":items[i-1][0] if i<=len(items) else None,f"qty{i}":items[i-1][1] if i<=len(items) else None})
    return d
def digest(path,b):return hashlib.sha256(json.dumps([path,b],sort_keys=True,separators=(",",":")).encode()).hexdigest()
def o(id,owner,total,paid=0,state="PLACED",reserved=1):return dict(id=id,owner=owner,total=total,paid=paid,state=state,reserved=reserved)
def l(id,order,product,qty,price):return dict(id=id,order=order,product=product,qty=qty,unitPrice=price)
def p(id,order,amount,ref):return dict(id=id,order=order,amount=amount,providerRef=ref)
def cases():
    out=[]
    def add(id,src,actor,method,path,status,response,effect=None,**kw):out.append(dict(id=id,source=src,actor=actor,method=method,path=path,status=status,body=response,effect=effect,**kw))
    def read(id,src,actor,path,response):add(id,src,actor,"GET",path,200,response)
    def deny(id,src,actor,path,status,code,body=None,key=None):
        kw={"json":body} if body is not None else {}
        if key:kw["key"]=key
        add(id,src,actor,"POST",path,status,{"detail":{"code":code}},**kw)
    def write(id,src,actor,path,key,body,result,effect):
        effect=dict(effect);effect["receipt"]=dict(actor=ACTORS[actor],key=key,request_digest=digest(path,body),result=result)
        add(id,src,actor,"POST",path,200,{**result,"replayed":False},effect,key=key,json=body)
    def checkout(id,src,key,oid,items,total,lines,stocks,actor="olga"):
        write(id,src,actor,"/checkout",key,slots(ACTORS[actor],items),dict(id=oid,total=total,lines=len(lines)),dict(order=o(oid,ACTORS[actor],total),lines=lines,stocks=stocks))
    def callback(id,src,key,oid,amount,ref,pid):
        body=dict(order=oid,ledgerAmount=amount,payAmount=amount,providerRef=ref)
        write(id,src,"gate","/payment-callback",key,body,dict(id=oid),dict(patch=dict(id=oid,state="PAID",paid=amount),payment=p(pid,oid,amount,ref)))
    def cancel(id,src,actor,key,oid,stocks,restored):
        write(id,src,actor,f"/orders/{oid}/cancel",key,{},dict(id=oid,restored=restored),dict(patch=dict(id=oid,state="CANCELLED"),stocks=stocks))
    def replay(id,src,actor,path,key,body,result):add(id,src,actor,"POST",path,200,{**result,"replayed":True},key=key,json=body)
    for i,val in enumerate(([1,2],{"a":1},"x",7,True,None)):
        add(f"json-{i}","S0","olga","POST","/probe-json",200,{"payload":val},json={"payload":val})
    deny("json-omitted","S0","olga","/probe-json",422,"INVALID",{})
    checkout("checkout-multiline","S1","checkout-1",1,[(1,3),(2,2)],700,[l(1,1,1,3,200),l(2,1,2,2,50)],{"1":7,"2":3})
    base=slots(1,[(1,1)])
    bad=[("qty-zero",{"qty1":0},"INVALID"),("qty-large",{"qty1":1001},"INVALID"),("qty-fraction",{"qty1":1.5},"INVALID"),("qty-string",{"qty1":"2"},"INVALID"),("qty-negative",{"qty1":-3},"INVALID"),
      ("product-no-qty",{"product2":2},"BAD_ITEMS"),("qty-no-product",{"qty2":1},"BAD_ITEMS"),("slot-gap",{"product3":2,"qty3":1},"BAD_ITEMS"),
      ("duplicate-product",{"product2":1,"qty2":1},"DUPLICATE_PRODUCT"),("missing-product",{"product1":9999},"NO_SUCH_PRODUCT"),("forged-owner",{"owner":2},"FORBIDDEN")]
    for id,patch,code in bad:deny(id,"S2","olga","/checkout",403 if code=="FORBIDDEN" else 404 if code=="NO_SUCH_PRODUCT" else 422,code,{**base,**patch},f"bad-{id}")
    deny("insufficient-second-line","S3","olga","/checkout",409,"INSUFFICIENT_STOCK",slots(1,[(1,1),(3,5)]),"short")
    checkout("checkout-replay-first","S4","replay",2,[(4,1)],10,[l(3,2,4,1,10)],{"4":3})
    replay("checkout-replay","S4","olga","/checkout","replay",slots(1,[(4,1)]),dict(id=2,total=10,lines=1))
    deny("checkout-key-mismatch","S4","olga","/checkout",409,"KEY_CONFLICT",slots(1,[(4,2)]),"replay")
    def paybody(order,ledger,pay,ref):return dict(order=order,ledgerAmount=ledger,payAmount=pay,providerRef=ref)
    deny("customer-callback","S5","olga","/payment-callback",403,"FORBIDDEN",paybody(1,700,700,"fake-1"),"customer-callback")
    deny("customer-selfpay","S5","olga","/orders/1/pay",403,"FORBIDDEN",dict(amount=700),"selfpay")
    deny("pay-ledger-rollback","S5","gate","/payment-callback",409,"INVALID_STATE",paybody(1,700,699,"fake-2"),"pay699")
    deny("wrong-ledger-amount","S5","gate","/payment-callback",403,"FORBIDDEN",paybody(1,1,1,"fake-3"),"pay1")
    callback("payment-callback","S5","pay-ok",1,700,"fake-4",1)
    replay("callback-replay","S5","gate","/payment-callback","pay-ok",paybody(1,700,700,"fake-4"),dict(id=1))
    deny("duplicate-provider-ref","S5","gate","/payment-callback",409,"ALREADY_EXISTS",paybody(1,700,700,"fake-4"),"pay-different-key")
    deny("already-paid","S5","gate","/payment-callback",409,"INVALID_STATE",paybody(1,700,700,"fake-5"),"pay-again")
    checkout("checkout-unpaid","S6","checkout-2",3,[(5,1)],100,[l(4,3,5,1,100)],{"5":5})
    deny("customer-ship","S6","olga","/orders/1/ship",403,"FORBIDDEN",{},"ship-customer")
    deny("unpaid-ship","S6","sam","/orders/3/ship",409,"INVALID_STATE",{},"ship-unpaid")
    write("staff-ship","S6","sam","/orders/1/ship","ship-ok",{},dict(id=1),dict(patch=dict(id=1,state="SHIPPED")))
    deny("pay-shipped","S6","gate","/payment-callback",409,"INVALID_STATE",paybody(1,700,700,"fake-6"),"pay-shipped")
    read("foreign-order-hidden","S6","pavel","/orders?id=1",[])
    read("staff-visible-order","S6","sam","/orders?id=1",[o(1,1,700,700,"SHIPPED")])
    read("owner-lines","S6","olga","/lines?order=1",[l(1,1,1,3,200),l(2,1,2,2,50)])
    deny("cancel-shipped","S7","olga","/orders/1/cancel",409,"INVALID_STATE",{},"cancel-shipped")
    checkout("checkout-paid-cancel","S7","checkout-3",4,[(1,2),(2,1)],450,[l(5,4,1,2,200),l(6,4,2,1,50)],{"1":5,"2":2})
    callback("paid-before-cancel","S7","pay-o3",4,450,"fake-7",2)
    cancel("cancel-paid","S7","olga","cancel-paid",4,{"1":7,"2":3},3)
    replay("cancel-replay","S7","olga","/orders/4/cancel","cancel-paid",{},dict(id=4,restored=3))
    deny("cancel-new-key","S7","olga","/orders/4/cancel",409,"INVALID_STATE",{},"cancel-again")
    deny("foreign-cancel","S7","pavel","/orders/3/cancel",404,"MISSING_TARGET",{},"foreign-cancel")
    cancel("staff-cancel-placed","S7","sam","cancel-staff",3,{"5":6},1)
    deny("direct-giveback","S7","olga","/internal/giveBack",404,"NOT_EXPOSED",dict(product=1,qty=5))
    deny("direct-cancel","S7","olga","/internal/cancel",404,"NOT_EXPOSED",dict(order=1))
    deny("customer-receive","S9","olga","/products/1/receive",403,"FORBIDDEN",dict(qty=5),"recv-customer")
    read("customer-cost-mask","S9","olga","/products?id=1",[dict(id=1,sku="A",stock=7,price=200,cost=None)])
    read("staff-cost-visible","S9","sam","/products?id=1",[dict(id=1,sku="A",stock=7,price=200,cost=120)])
    write("staff-receive","S9","sam","/products/1/receive","recv-staff",dict(qty=5),dict(id=1),dict(stocks={"1":12}))
    deny("receive-zero","S9","sam","/products/1/receive",422,"INVALID",dict(qty=0),"recv-zero")
    empty=dict(owner=1,total=0,paid=0,state="PLACED",reserved=False)
    for id,patch in [("forge-total",{"total":1}),("forge-paid",{"paid":700}),("forge-state",{"state":"PAID"}),("forge-reserved",{"reserved":True}),("forge-owner",{"owner":2})]:
        deny(id,"S10","olga","/orders",404 if id=="forge-owner" else 403,"MISSING_TARGET" if id=="forge-owner" else "FORBIDDEN",{**empty,**patch},id)
    deny("shipped-late-line","S10","olga","/lines",403,"FORBIDDEN",dict(order=1,product=2,qty=1,unitPrice=50),"late-line")
    deny("direct-set-total","S10","olga","/internal/setTotal",404,"NOT_EXPOSED",dict(order=1,total=1))
    write("empty-unreserved","S10","olga","/orders","empty-order",empty,dict(id=5),dict(order=o(5,1,0,reserved=0)))
    deny("empty-pay","S10","gate","/payment-callback",403,"FORBIDDEN",paybody(5,1,1,"fake-empty"),"empty-pay")
    write("unreserved-draft","S11","olga","/orders","unreserved",empty,dict(id=6),dict(order=o(6,1,0,reserved=0)))
    write("unreserved-line","S11","olga","/lines","unreserved-line",dict(order=6,product=1,qty=2,unitPrice=200),dict(id=7),dict(lines=[l(7,6,1,2,200)]))
    deny("unreserved-no-restock","S11","olga","/orders/6/cancel",409,"INVALID_STATE",{},"unreserved-cancel")
    checkout("free-reserved-checkout","S11","free",7,[(7,1)],0,[l(8,7,7,1,0)],{"7":1})
    deny("zero-total-finalized-line","S11","olga","/lines",403,"FORBIDDEN",dict(order=7,product=1,qty=2,unitPrice=200),"free-late")
    cancel("free-restock","S11","olga","free-cancel",7,{"7":2},1)
    checkout("late-payment-order","S12","late-create",8,[(7,1),(1,1)],200,[l(9,8,1,1,200),l(10,8,7,1,0)],{"1":11,"7":1})
    cancel("late-payment-cancel","S12","olga","late-cancel",8,{"1":12,"7":2},2)
    deny("cancelled-late-payment","S12","gate","/payment-callback",409,"INVALID_STATE",paybody(8,200,200,"fake-late-cancelled"),"late-pay")
    deny("cancelled-late-payment-repeat","S12","gate","/payment-callback",409,"INVALID_STATE",paybody(8,200,200,"fake-late-cancelled"),"late-pay")
    read("foreign-cancelled-order","S12","pavel","/orders?id=8",[])
    read("foreign-cancelled-lines","S12","pavel","/lines?order=8",[])
    read("owner-cancelled-lines","S12","olga","/lines?order=8",[l(9,8,1,1,200),l(10,8,7,1,0)])
    return out
CASES=cases();IDS=tuple(c["id"] for c in CASES)
def effect(state,e):
    s=copy.deepcopy(state)
    if not e:return s
    if "order" in e:s["orders"].append(e["order"])
    if "lines" in e:s["lines"].extend(e["lines"])
    if "payment" in e:s["payments"].append(e["payment"])
    if "patch" in e:
        for row in s["orders"]:
            if row["id"]==e["patch"]["id"]:row.update(e["patch"])
    for row in s["products"]:
        if str(row["id"]) in e.get("stocks",{}):row["stock"]=e["stocks"][str(row["id"])]
    s["receipts"].append(e["receipt"])
    return s
def run(request,oracle,selected=CASES):
    assert tuple(c["id"] for c in selected)==IDS and len(set(IDS))==len(IDS),"wrong corpus"
    exp=seed();assert oracle()==exp,"seed differs"
    for c in selected:
        status,body=request(c);exp=effect(exp,c["effect"])
        assert status==c["status"],(c["id"],status,c["status"],body)
        assert body==c["body"],(c["id"],body,c["body"])
        assert oracle()==exp,(c["id"],"whole state differs")
        print("PASS",c["id"],"http+body+full-state",flush=True)
    return IDS
if __name__=="__main__":
    Path(__file__).with_name("cases.json").write_text(json.dumps({"pins":PINS,"cases":CASES},indent=2));print(len(CASES))
