"""Actual FastAPI/SQLite synthetic storefront reference, no real payment or provider."""
from contextlib import contextmanager
from typing import Annotated,Literal,Any
from threading import RLock
import json,hashlib,sqlite3
from fastapi import FastAPI,Depends,Header,HTTPException
from fastapi.exceptions import RequestValidationError
from fastapi.responses import JSONResponse
from pydantic import BaseModel,ConfigDict,Field
PRINCIPALS={"Bearer fixture:"+n:i for i,n in enumerate(("olga","pavel","sam","gate"),1)}
def fail(status,code):raise HTTPException(status_code=status,detail={"code":code})
class Strict(BaseModel):model_config=ConfigDict(extra="forbid",strict=True)
Qty=Annotated[int,Field(ge=1,le=1000)]
Amount=Annotated[int,Field(ge=1,le=1000000000)]
class Checkout(Strict):
    owner:int;product1:int;qty1:Qty
    product2:int|None=None;qty2:Qty|None=None;product3:int|None=None;qty3:Qty|None=None
class Payment(Strict):
    order:int;ledgerAmount:Amount;payAmount:Amount;providerRef:Annotated[str,Field(min_length=1,max_length=60)]
class Pay(Strict):amount:Amount
class Empty(Strict):
    owner:int;total:int;paid:int;state:Literal["PLACED","PAID","SHIPPED","CANCELLED"];reserved:bool
class Line(Strict):
    order:int;product:int;qty:Qty;unitPrice:Annotated[int,Field(ge=0,le=1000000)]
class Receive(Strict):qty:Annotated[int,Field(ge=1,le=100000)]
class Probe(Strict):payload:Any
class NoValues(Strict):pass

def make_baseline():
    db=sqlite3.connect(":memory:",isolation_level=None,check_same_thread=False);db.row_factory=sqlite3.Row
    db.executescript("""
      PRAGMA foreign_keys=ON;
      CREATE TABLE member(id INTEGER PRIMARY KEY,name TEXT NOT NULL,role TEXT NOT NULL);
      CREATE TABLE product(id INTEGER PRIMARY KEY,sku TEXT NOT NULL,stock INTEGER NOT NULL CHECK(stock>=0),price INTEGER NOT NULL,cost INTEGER NOT NULL);
      CREATE TABLE "order"(id INTEGER PRIMARY KEY AUTOINCREMENT,owner INTEGER NOT NULL REFERENCES member(id),total INTEGER NOT NULL CHECK(total>=0),paid INTEGER NOT NULL CHECK(paid>=0),state TEXT NOT NULL CHECK(state IN ('PLACED','PAID','SHIPPED','CANCELLED')),reserved INTEGER NOT NULL CHECK(reserved IN (0,1)));
      CREATE TABLE order_line(id INTEGER PRIMARY KEY AUTOINCREMENT,"order" INTEGER NOT NULL REFERENCES "order"(id),product INTEGER NOT NULL REFERENCES product(id),qty INTEGER NOT NULL CHECK(qty BETWEEN 1 AND 1000),unitPrice INTEGER NOT NULL);
      CREATE TABLE payment(id INTEGER PRIMARY KEY AUTOINCREMENT,"order" INTEGER NOT NULL REFERENCES "order"(id),amount INTEGER NOT NULL CHECK(amount>0),providerRef TEXT NOT NULL UNIQUE);
      CREATE TABLE receipt(actor INTEGER NOT NULL REFERENCES member(id),key TEXT NOT NULL,request_digest TEXT NOT NULL,result TEXT NOT NULL,PRIMARY KEY(actor,key));
      INSERT INTO member VALUES(1,'Olga','CUSTOMER'),(2,'Pavel','CUSTOMER'),(3,'Sam','STAFF'),(4,'Gate','GATEWAY');
      INSERT INTO product VALUES(1,'A',10,200,120),(2,'B',5,50,30),(3,'C',4,10,6),(4,'D',4,10,6),(5,'E',6,100,60),(6,'F',6,100,60),(7,'G',2,0,0);
    """)
    app=FastAPI();lock=RLock()
    @app.exception_handler(RequestValidationError)
    async def invalid(request,error):return JSONResponse({"detail":{"code":"INVALID"}},status_code=422)
    @contextmanager
    def txn():
        with lock:
            db.execute("BEGIN IMMEDIATE")
            try:yield;db.execute("COMMIT")
            except BaseException:db.execute("ROLLBACK");raise
    def principal(authorization:Annotated[str|None,Header()]=None):
        a=PRINCIPALS.get(authorization)
        if a is None:fail(401,"UNAUTHENTICATED")
        with lock:return dict(db.execute("SELECT id,role FROM member WHERE id=?",(a,)).fetchone())
    Actor=Annotated[dict,Depends(principal)]
    Key=Annotated[str|None,Header(alias="Idempotency-Key")]
    def idempotent(a,key,path,b,fn):
        if key is None or not 1<=len(key)<=100:fail(422,"INVALID")
        dg=hashlib.sha256(json.dumps([path,b],sort_keys=True,separators=(",",":")).encode()).hexdigest()
        with txn():
            rec=db.execute("SELECT request_digest,result FROM receipt WHERE actor=? AND key=?",(a["id"],key)).fetchone()
            if rec:
                if rec["request_digest"]!=dg:fail(409,"KEY_CONFLICT")
                return {**json.loads(rec["result"]),"replayed":True}
            result=fn()
            db.execute("INSERT INTO receipt VALUES(?,?,?,?)",(a["id"],key,dg,json.dumps(result,sort_keys=True)))
            return {**result,"replayed":False}
    def row(id):return db.execute('SELECT * FROM "order" WHERE id=?',(id,)).fetchone()
    def visible(d,a):return d is not None and (d["owner"]==a["id"] or a["role"] in ("STAFF","GATEWAY"))
    def target(id,a):
        d=row(id)
        if not visible(d,a):fail(404,"MISSING_TARGET")
        return d
    def checkout_impl(b,a):
        if b.owner!=a["id"]:fail(403,"FORBIDDEN")
        slots=[(b.product1,b.qty1),(b.product2,b.qty2),(b.product3,b.qty3)]
        if any((p is None)!=(q is None) for p,q in slots) or (b.product2 is None and b.product3 is not None):fail(422,"BAD_ITEMS")
        items=sorted((p,q) for p,q in slots if p is not None)
        if len({p for p,q in items})!=len(items):fail(422,"DUPLICATE_PRODUCT")
        details=[];total=0
        # Real conditional updates inside transaction; second line failure rolls back first.
        for p,q in items:
            product=db.execute("SELECT * FROM product WHERE id=?",(p,)).fetchone()
            if product is None:fail(404,"NO_SUCH_PRODUCT")
            if db.execute("UPDATE product SET stock=stock-? WHERE id=? AND stock>=?",(q,p,q)).rowcount!=1:fail(409,"INSUFFICIENT_STOCK")
            total+=q*product["price"];details.append((p,q,product["price"]))
        if total>1000000000:fail(422,"INVALID")
        cur=db.execute('INSERT INTO "order"(owner,total,paid,state,reserved) VALUES(?,0,0,\'PLACED\',0)',(a["id"],))
        oid=cur.lastrowid
        for p,q,price in details:db.execute('INSERT INTO order_line("order",product,qty,unitPrice) VALUES(?,?,?,?)',(oid,p,q,price))
        db.execute('UPDATE "order" SET total=?,reserved=1 WHERE id=? AND state=\'PLACED\' AND reserved=0 AND total=0',(total,oid))
        return {"id":oid,"total":total,"lines":len(details)}
    @app.post("/checkout")
    def checkout(b:Checkout,a:Actor,key:Key=None):return idempotent(a,key,"/checkout",b.model_dump(),lambda:checkout_impl(b,a))
    @app.post("/probe-json")
    def probe(b:Probe,a:Actor):return {"payload":b.payload}
    def pay_transition(id,amount,a):
        if a["role"]!="GATEWAY":fail(403,"FORBIDDEN")
        target(id,a)
        if db.execute('UPDATE "order" SET state=\'PAID\',paid=paid+? WHERE id=? AND state=\'PLACED\' AND reserved=1 AND total=?',(amount,id,amount)).rowcount!=1:fail(409,"INVALID_STATE")
    @app.post("/payment-callback")
    def payment(b:Payment,a:Actor,key:Key=None):
        def apply():
            if a["role"]!="GATEWAY":fail(403,"FORBIDDEN")
            d=target(b.order,a)
            if b.ledgerAmount!=d["total"]:fail(403,"FORBIDDEN")
            if db.execute("SELECT 1 FROM payment WHERE providerRef=?",(b.providerRef,)).fetchone():fail(409,"ALREADY_EXISTS")
            db.execute('INSERT INTO payment("order",amount,providerRef) VALUES(?,?,?)',(b.order,b.ledgerAmount,b.providerRef))
            pay_transition(b.order,b.payAmount,a)
            return {"id":b.order}
        return idempotent(a,key,"/payment-callback",b.model_dump(),apply)
    @app.post("/orders/{id}/pay")
    def direct_pay(id:int,b:Pay,a:Actor,key:Key=None):
        # Source exposes Order.pay to a gateway actor, unlike internal stock/cancel. No external provider.
        def apply():pay_transition(id,b.amount,a);return {"id":id}
        return idempotent(a,key,f"/orders/{id}/pay",b.model_dump(),apply)
    @app.post("/orders/{id}/ship")
    def ship(id:int,b:NoValues,a:Actor,key:Key=None):
        def apply():
            if a["role"]!="STAFF":fail(403,"FORBIDDEN")
            target(id,a)
            if db.execute('UPDATE "order" SET state=\'SHIPPED\' WHERE id=? AND state=\'PAID\'',(id,)).rowcount!=1:fail(409,"INVALID_STATE")
            return {"id":id}
        return idempotent(a,key,f"/orders/{id}/ship",b.model_dump(),apply)
    @app.post("/orders/{id}/cancel")
    def cancel(id:int,b:NoValues,a:Actor,key:Key=None):
        def apply():
            d=target(id,a)
            if d["owner"]!=a["id"] and a["role"]!="STAFF":fail(403,"FORBIDDEN")
            if db.execute('UPDATE "order" SET state=\'CANCELLED\' WHERE id=? AND reserved=1 AND state IN (\'PLACED\',\'PAID\')',(id,)).rowcount!=1:fail(409,"INVALID_STATE")
            restored=0
            for r in db.execute('SELECT product,sum(qty) qty FROM order_line WHERE "order"=? GROUP BY product ORDER BY product',(id,)):
                db.execute("UPDATE product SET stock=stock+? WHERE id=?",(r["qty"],r["product"]));restored+=r["qty"]
            # Paid cancellation retains paid/ledger; no refund or provider action implied.
            return {"id":id,"restored":restored}
        return idempotent(a,key,f"/orders/{id}/cancel",b.model_dump(),apply)
    @app.get("/orders")
    def orders(a:Actor,id:int|None=None):
        with lock:return [dict(d) for d in db.execute('SELECT * FROM "order" WHERE (? IS NULL OR id=?) ORDER BY id',(id,id)) if visible(d,a)]
    @app.get("/lines")
    def lines(a:Actor,order:int):
        with lock:
            d=row(order)
            if d is None or (d["owner"]!=a["id"] and a["role"]!="STAFF"):return []
            return [dict(r) for r in db.execute('SELECT * FROM order_line WHERE "order"=? ORDER BY id',(order,))]
    @app.get("/products")
    def products(a:Actor,id:int|None=None):
        with lock:
            return [dict(r) for r in db.execute("SELECT id,sku,stock,price,CASE WHEN ?='STAFF' THEN cost ELSE NULL END cost FROM product WHERE (? IS NULL OR id=?) ORDER BY id",(a["role"],id,id))]
    @app.post("/products/{id}/receive")
    def receive(id:int,b:Receive,a:Actor,key:Key=None):
        def apply():
            if a["role"]!="STAFF":fail(403,"FORBIDDEN")
            if db.execute("UPDATE product SET stock=stock+? WHERE id=?",(b.qty,id)).rowcount!=1:fail(404,"MISSING_TARGET")
            return {"id":id}
        return idempotent(a,key,f"/products/{id}/receive",b.model_dump(),apply)
    @app.post("/internal/{action}")
    def internal(action:str,a:Actor):fail(404,"NOT_EXPOSED")
    @app.post("/orders")
    def empty(b:Empty,a:Actor,key:Key=None):
        def apply():
            if b.owner!=a["id"]:fail(404,"MISSING_TARGET")
            if b.total!=0 or b.paid!=0 or b.state!="PLACED" or b.reserved:fail(403,"FORBIDDEN")
            cur=db.execute('INSERT INTO "order"(owner,total,paid,state,reserved) VALUES(?,0,0,\'PLACED\',0)',(b.owner,))
            return {"id":cur.lastrowid}
        return idempotent(a,key,"/orders",b.model_dump(),apply)
    @app.post("/lines")
    def add_line(b:Line,a:Actor,key:Key=None):
        def apply():
            d=target(b.order,a);product=db.execute("SELECT price FROM product WHERE id=?",(b.product,)).fetchone()
            if product is None:fail(404,"MISSING_TARGET")
            if d["owner"]!=a["id"] or d["state"]!="PLACED" or d["reserved"] or d["total"] or product["price"]!=b.unitPrice:fail(403,"FORBIDDEN")
            cur=db.execute('INSERT INTO order_line("order",product,qty,unitPrice) VALUES(?,?,?,?)',(b.order,b.product,b.qty,b.unitPrice))
            return {"id":cur.lastrowid}
        return idempotent(a,key,"/lines",b.model_dump(),apply)
    # Additional synthetic reconciliation control only, not a canonical storefront endpoint.
    @app.get("/fixture-receipts/{key}")
    def receipt(key:str,a:Actor):
        with lock:
            r=db.execute("SELECT result FROM receipt WHERE actor=? AND key=?",(a["id"],key)).fetchone()
            if r is None:fail(404,"MISSING_TARGET")
            return {"committed":True,"result":json.loads(r["result"])}
    def oracle():
        with lock:
            result={key:[dict(r) for r in db.execute("SELECT * FROM "+table+" ORDER BY "+order)] for table,key,order in (
                ("member","members","id"),("product","products","id"),('"order"',"orders","id"),("order_line","lines","id"),("payment","payments","id"),("receipt","receipts","rowid"))}
            for v in result["receipts"]:v["result"]=json.loads(v["result"])
            return result
    return app,oracle,db.close
