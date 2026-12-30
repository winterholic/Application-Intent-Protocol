"""Synthetic Orders declarative target-a adapter; explicit intentional unsigned total limitation."""
from contextlib import contextmanager
from threading import RLock
from typing import Annotated,Literal
import json,sqlite3,hashlib
from fastapi import FastAPI,Depends,Header,HTTPException
from fastapi.exceptions import RequestValidationError
from fastapi.responses import JSONResponse
from pydantic import BaseModel,ConfigDict,Field
PRINCIPALS={"Bearer fixture:olga":1,"Bearer fixture:pavel":2}
def fail(status,code):raise HTTPException(status_code=status,detail={"code":code})
class Strict(BaseModel):model_config=ConfigDict(extra="forbid",strict=True)
class OrderValues(Strict):
    owner:int;total:Annotated[int,Field(ge=0,le=1000000000)];placed:Literal[True]
class LineValues(Strict):
    product:int;qty:Annotated[int,Field(ge=1,le=1000)];unitPrice:Annotated[int,Field(ge=0,le=1000000)]
class Ref(Strict):created:Annotated[int,Field(ge=0)]
class Refs(Strict):order:Ref
class ProductTarget(Strict):ids:Annotated[list[int],Field(min_length=1,max_length=1)]
class TakeInput(Strict):qty:Annotated[int,Field(ge=1,le=1000)]
class OrderOp(Strict):create:Literal["Order"];values:OrderValues
class LineOp(Strict):create:Literal["OrderLine"];values:LineValues;refs:Refs
class TakeOp(Strict):apply:Literal["Product.take"];target:ProductTarget;input:TakeInput
class Bundle(Strict):atomic:Annotated[list[OrderOp|LineOp|TakeOp],Field(min_length=1,max_length=20)]
def make_baseline():
    db=sqlite3.connect(":memory:",isolation_level=None,check_same_thread=False);db.row_factory=sqlite3.Row
    db.executescript("""
      PRAGMA foreign_keys=ON;
      CREATE TABLE member(id INTEGER PRIMARY KEY,name TEXT NOT NULL);
      CREATE TABLE product(id INTEGER PRIMARY KEY,sku TEXT NOT NULL UNIQUE,stock INTEGER NOT NULL CHECK(stock>=0),price INTEGER NOT NULL);
      CREATE TABLE "order"(id INTEGER PRIMARY KEY AUTOINCREMENT,owner INTEGER NOT NULL REFERENCES member(id),total INTEGER NOT NULL CHECK(total>=0),placed INTEGER NOT NULL CHECK(placed=1));
      CREATE TABLE order_line(id INTEGER PRIMARY KEY AUTOINCREMENT,"order" INTEGER NOT NULL REFERENCES "order"(id),product INTEGER NOT NULL REFERENCES product(id),qty INTEGER NOT NULL CHECK(qty BETWEEN 1 AND 1000),unitPrice INTEGER NOT NULL);
      CREATE TABLE receipt(actor INTEGER NOT NULL REFERENCES member(id),key TEXT NOT NULL,request_digest TEXT NOT NULL,result TEXT NOT NULL,PRIMARY KEY(actor,key));
      INSERT INTO member VALUES(1,'Olga'),(2,'Pavel');
      INSERT INTO product VALUES(1,'A',10,200),(2,'B',5,50),(3,'C',5,10),(4,'D',3,10),(5,'E',4,10),(6,'F',4,10),(7,'G',4,10);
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
        return a
    Actor=Annotated[int,Depends(principal)]
    @app.get("/products")
    def products(a:Actor):
        with lock:return [dict(r) for r in db.execute("SELECT * FROM product ORDER BY id")]
    @app.get("/orders")
    def orders(a:Actor):
        with lock:return [dict(r) for r in db.execute('SELECT id,total,placed FROM "order" WHERE owner=? ORDER BY id',(a,))]
    @app.get("/lines")
    def lines(a:Actor,order:int):
        with lock:return [dict(r) for r in db.execute('SELECT l.id,l.product,l.qty,l.unitPrice FROM order_line l JOIN "order" o ON l."order"=o.id WHERE o.id=? AND o.owner=? ORDER BY l.id',(order,a))]
    @app.post("/bundle")
    def bundle(b:Bundle,a:Actor,idempotency_key:Annotated[str|None,Header()]=None):
        if idempotency_key is None or not 1<=len(idempotency_key)<=100:fail(422,"INVALID")
        # Fully parsed strict request, stable digest; canonical target-a exposes independent operations.
        body=b.model_dump();dg=hashlib.sha256(json.dumps(body,sort_keys=True,separators=(",",":")).encode()).hexdigest()
        with txn():
            receipt=db.execute("SELECT request_digest,result FROM receipt WHERE actor=? AND key=?",(a,idempotency_key)).fetchone()
            if receipt:
                if receipt["request_digest"]!=dg:fail(409,"KEY_CONFLICT")
                return {**json.loads(receipt["result"]),"replayed":True}
            created=[]
            for op in b.atomic:
                if isinstance(op,OrderOp):
                    if op.values.owner!=a:fail(403,"FORBIDDEN")
                    # Deliberately matches declarative source: total is caller-supplied, never server-calculated.
                    cur=db.execute('INSERT INTO "order"(owner,total,placed) VALUES(?,?,1)',(a,op.values.total))
                    created.append({"resource":"Order","id":cur.lastrowid})
                elif isinstance(op,LineOp):
                    ref=op.refs.order.created
                    if ref>=len(created) or created[ref]["resource"]!="Order":fail(422,"INVALID")
                    oid=created[ref]["id"]
                    if db.execute('SELECT 1 FROM "order" WHERE id=? AND owner=?',(oid,a)).fetchone() is None:fail(403,"FORBIDDEN")
                    p=db.execute("SELECT price FROM product WHERE id=?",(op.values.product,)).fetchone()
                    if p is None:fail(404,"MISSING_TARGET")
                    if p["price"]!=op.values.unitPrice:fail(403,"FORBIDDEN")
                    cur=db.execute('INSERT INTO order_line("order",product,qty,unitPrice) VALUES(?,?,?,?)',(oid,op.values.product,op.values.qty,op.values.unitPrice))
                    created.append({"resource":"OrderLine","id":cur.lastrowid})
                else:
                    id=op.target.ids[0];qty=op.input.qty
                    if db.execute("SELECT 1 FROM product WHERE id=?",(id,)).fetchone() is None:fail(404,"MISSING_TARGET")
                    if db.execute("UPDATE product SET stock=stock-? WHERE id=? AND stock>=?",(qty,id,qty)).rowcount!=1:fail(409,"INVALID_STATE")
            result={"created":created,"replayed":False}
            db.execute("INSERT INTO receipt VALUES(?,?,?,?)",(a,idempotency_key,dg,json.dumps(result,sort_keys=True)))
            return result
    def oracle():
        with lock:
            return {key:[dict(r) for r in db.execute("SELECT * FROM "+table+" ORDER BY "+order)] for table,key,order in (
                ("member","members","id"),("product","products","id"),('"order"',"orders","id"),("order_line","lines","id"),("receipt","receipts","rowid"))}
    return app,oracle,db.close
