"use strict";
require("reflect-metadata");
const {DatabaseSync}=require("node:sqlite");
const {createHash}=require("node:crypto");
const {Controller,Module,Get,Post,Req,HttpCode,HttpException,UseGuards}=require("@nestjs/common");
const {NestFactory}=require("@nestjs/core");
const {ExpressAdapter}=require("@nestjs/platform-express");
const {resolve}=require("node:path");
const {existsSync}=require("node:fs");
const file=process.argv[2];
if(!file||existsSync(file))throw Error("require fresh fixture DB");
const db=new DatabaseSync(resolve(file));
db.exec(`
PRAGMA foreign_keys=ON;
CREATE TABLE member(id INTEGER PRIMARY KEY,name TEXT NOT NULL,role TEXT NOT NULL);
CREATE TABLE product(id INTEGER PRIMARY KEY,sku TEXT NOT NULL,stock INTEGER NOT NULL CHECK(stock>=0),price INTEGER NOT NULL,cost INTEGER NOT NULL);
CREATE TABLE "order"(id INTEGER PRIMARY KEY AUTOINCREMENT,owner INTEGER NOT NULL REFERENCES member(id),total INTEGER NOT NULL CHECK(total>=0),paid INTEGER NOT NULL CHECK(paid>=0),state TEXT NOT NULL CHECK(state IN ('PLACED','PAID','SHIPPED','CANCELLED')),reserved INTEGER NOT NULL CHECK(reserved IN (0,1)));
CREATE TABLE order_line(id INTEGER PRIMARY KEY AUTOINCREMENT,"order" INTEGER NOT NULL REFERENCES "order"(id),product INTEGER NOT NULL REFERENCES product(id),qty INTEGER NOT NULL CHECK(qty BETWEEN 1 AND 1000),unitPrice INTEGER NOT NULL);
CREATE TABLE payment(id INTEGER PRIMARY KEY AUTOINCREMENT,"order" INTEGER NOT NULL REFERENCES "order"(id),amount INTEGER NOT NULL CHECK(amount>0),providerRef TEXT NOT NULL UNIQUE);
CREATE TABLE receipt(actor INTEGER NOT NULL REFERENCES member(id),key TEXT NOT NULL,request_digest TEXT NOT NULL,result TEXT NOT NULL,PRIMARY KEY(actor,key));
INSERT INTO member VALUES(1,'Olga','CUSTOMER'),(2,'Pavel','CUSTOMER'),(3,'Sam','STAFF'),(4,'Gate','GATEWAY');
INSERT INTO product VALUES(1,'A',10,200,120),(2,'B',5,50,30),(3,'C',4,10,6),(4,'D',4,10,6),(5,'E',6,100,60),(6,'F',6,100,60),(7,'G',2,0,0);
`);
const principals=new Map(["olga","pavel","sam","gate"].map((n,i)=>["Bearer fixture:"+n,i+1]));
const fail=(s,c)=>{throw new HttpException({detail:{code:c}},s)};
const txn=fn=>{db.exec("BEGIN IMMEDIATE");try{const r=fn();db.exec("COMMIT");return r}catch(e){db.exec("ROLLBACK");throw e}};
const integer=x=>Number.isSafeInteger(x);
const range=(lo,hi)=>x=>integer(x)&&lo<=x&&x<=hi;
const nullable=fn=>x=>x===null||fn(x);
const text=max=>x=>typeof x==="string"&&x.length>=1&&x.length<=max;
const choice=(...v)=>x=>v.includes(x);
const amount=range(1,1000000000);
function payload(obj,required,optional={}){
  if(!obj||typeof obj!=="object"||Array.isArray(obj)||Object.getPrototypeOf(obj)!==Object.prototype)fail(422,"INVALID");
  for(const k of Object.keys(required))if(!Object.hasOwn(obj,k))fail(422,"INVALID");
  for(const [k,v] of Object.entries(obj)){
    const fn=Object.hasOwn(required,k)?required[k]:(Object.hasOwn(optional,k)?optional[k]:null);
    if(!fn||!fn(v))fail(422,"INVALID");
  }
  return obj;
}
function param(v,def=null){
  if(v===undefined)return def;
  if(typeof v!=="string"||!/^[-+]?\d+$/.test(v)||!integer(Number(v)))fail(422,"INVALID");
  return Number(v);
}
function stable(x){
  if(Array.isArray(x))return "["+x.map(stable).join(",")+"]";
  if(x!==null&&typeof x==="object")return "{"+Object.keys(x).sort().map(k=>JSON.stringify(k)+":"+stable(x[k])).join(",")+"}";
  return JSON.stringify(x);
}
function idempotent(req,path,b,fn){
  const a=req.actor,key=req.headers["idempotency-key"];
  if(typeof key!=="string"||key.length<1||key.length>100)fail(422,"INVALID");
  const dg=createHash("sha256").update(stable([path,b])).digest("hex");
  return txn(()=>{
    const old=db.prepare("SELECT request_digest,result FROM receipt WHERE actor=? AND key=?").get(a.id,key);
    if(old){if(old.request_digest!==dg)fail(409,"KEY_CONFLICT");return {...JSON.parse(old.result),replayed:true}}
    const result=fn();
    db.prepare("INSERT INTO receipt VALUES(?,?,?,?)").run(a.id,key,dg,JSON.stringify(result));
    return {...result,replayed:false};
  });
}
const row=id=>db.prepare('SELECT * FROM "order" WHERE id=?').get(id);
const visible=(d,a)=>d&&(d.owner===a.id||["STAFF","GATEWAY"].includes(a.role));
const target=(id,a)=>{const d=row(id);if(!visible(d,a))fail(404,"MISSING_TARGET");return d};
function payTransition(id,value,a){
  if(a.role!=="GATEWAY")fail(403,"FORBIDDEN");target(id,a);
  if(db.prepare('UPDATE "order" SET state=\'PAID\',paid=paid+? WHERE id=? AND state=\'PLACED\' AND reserved=1 AND total=?').run(value,id,value).changes!==1)fail(409,"INVALID_STATE");
}
class PrincipalGuard{
  canActivate(context){
    const req=context.switchToHttp().getRequest(),id=principals.get(req.headers.authorization);
    const a=id?db.prepare("SELECT id,role FROM member WHERE id=?").get(id):null;
    if(!a)fail(401,"UNAUTHENTICATED");req.actor=a;return true;
  }
}
class StorefrontController{
  checkout(req){
    const a=req.actor;
    const b={product2:null,qty2:null,product3:null,qty3:null,...payload(req.body,{owner:integer,product1:integer,qty1:range(1,1000)},{product2:nullable(integer),qty2:nullable(range(1,1000)),product3:nullable(integer),qty3:nullable(range(1,1000))})};
    return idempotent(req,"/checkout",b,()=>{
      if(b.owner!==a.id)fail(403,"FORBIDDEN");
      const slots=[1,2,3].map(i=>[b["product"+i],b["qty"+i]]);
      if(slots.some(([p,q])=>(p===null)!==(q===null))||(b.product2===null&&b.product3!==null))fail(422,"BAD_ITEMS");
      const items=slots.filter(([p])=>p!==null).sort((a,b)=>a[0]-b[0]);
      if(new Set(items.map(x=>x[0])).size!==items.length)fail(422,"DUPLICATE_PRODUCT");
      let total=0;const details=[];
      for(const [p,q] of items){
        const product=db.prepare("SELECT * FROM product WHERE id=?").get(p);
        if(!product)fail(404,"NO_SUCH_PRODUCT");
        if(db.prepare("UPDATE product SET stock=stock-? WHERE id=? AND stock>=?").run(q,p,q).changes!==1)fail(409,"INSUFFICIENT_STOCK");
        total+=q*product.price;details.push([p,q,product.price]);
      }
      if(total>1000000000)fail(422,"INVALID");
      const oid=Number(db.prepare('INSERT INTO "order"(owner,total,paid,state,reserved) VALUES(?,0,0,\'PLACED\',0)').run(a.id).lastInsertRowid);
      for(const [p,q,price] of details)db.prepare('INSERT INTO order_line("order",product,qty,unitPrice) VALUES(?,?,?,?)').run(oid,p,q,price);
      if(db.prepare('UPDATE "order" SET total=?,reserved=1 WHERE id=? AND state=\'PLACED\' AND reserved=0 AND total=0').run(total,oid).changes!==1)fail(409,"INVALID_STATE");
      return {id:oid,total,lines:details.length};
    });
  }
  probe(req){return {payload:payload(req.body,{payload:()=>true}).payload}}
  payment(req){
    const a=req.actor,b=payload(req.body,{order:integer,ledgerAmount:amount,payAmount:amount,providerRef:text(60)});
    return idempotent(req,"/payment-callback",b,()=>{
      if(a.role!=="GATEWAY")fail(403,"FORBIDDEN");
      const d=target(b.order,a);
      if(b.ledgerAmount!==d.total)fail(403,"FORBIDDEN");
      if(db.prepare("SELECT 1 FROM payment WHERE providerRef=?").get(b.providerRef))fail(409,"ALREADY_EXISTS");
      db.prepare('INSERT INTO payment("order",amount,providerRef) VALUES(?,?,?)').run(b.order,b.ledgerAmount,b.providerRef);
      payTransition(b.order,b.payAmount,a);
      return {id:b.order};
    });
  }
  directPay(req){
    const a=req.actor,id=param(req.params.id),b=payload(req.body,{amount});
    return idempotent(req,"/orders/"+id+"/pay",b,()=>{payTransition(id,b.amount,a);return {id}});
  }
  ship(req){
    const a=req.actor,id=param(req.params.id),b=payload(req.body,{});
    return idempotent(req,"/orders/"+id+"/ship",b,()=>{
      if(a.role!=="STAFF")fail(403,"FORBIDDEN");target(id,a);
      if(db.prepare('UPDATE "order" SET state=\'SHIPPED\' WHERE id=? AND state=\'PAID\'').run(id).changes!==1)fail(409,"INVALID_STATE");
      return {id};
    });
  }
  cancel(req){
    const a=req.actor,id=param(req.params.id),b=payload(req.body,{});
    return idempotent(req,"/orders/"+id+"/cancel",b,()=>{
      const d=target(id,a);if(d.owner!==a.id&&a.role!=="STAFF")fail(403,"FORBIDDEN");
      if(db.prepare('UPDATE "order" SET state=\'CANCELLED\' WHERE id=? AND reserved=1 AND state IN (\'PLACED\',\'PAID\')').run(id).changes!==1)fail(409,"INVALID_STATE");
      let restored=0;
      for(const r of db.prepare('SELECT product,sum(qty) qty FROM order_line WHERE "order"=? GROUP BY product ORDER BY product').all(id)){
        db.prepare("UPDATE product SET stock=stock+? WHERE id=?").run(r.qty,r.product);restored+=r.qty;
      }
      // Paid/ledger retained, no refund.
      return {id,restored};
    });
  }
  orders(req){
    const a=req.actor,id=param(req.query.id);
    return db.prepare('SELECT * FROM "order" WHERE (? IS NULL OR id=?) ORDER BY id').all(id,id).filter(d=>visible(d,a));
  }
  empty(req){
    const a=req.actor,b=payload(req.body,{owner:integer,total:integer,paid:integer,state:choice("PLACED","PAID","SHIPPED","CANCELLED"),reserved:x=>typeof x==="boolean"});
    return idempotent(req,"/orders",b,()=>{
      if(b.owner!==a.id)fail(404,"MISSING_TARGET");
      if(b.total!==0||b.paid!==0||b.state!=="PLACED"||b.reserved)fail(403,"FORBIDDEN");
      const r=db.prepare('INSERT INTO "order"(owner,total,paid,state,reserved) VALUES(?,0,0,\'PLACED\',0)').run(a.id);
      return {id:Number(r.lastInsertRowid)};
    });
  }
  lines(req){
    const a=req.actor,id=param(req.query.order),d=row(id);
    if(!d||(d.owner!==a.id&&a.role!=="STAFF"))return [];
    return db.prepare('SELECT * FROM order_line WHERE "order"=? ORDER BY id').all(id);
  }
  addLine(req){
    const a=req.actor,b=payload(req.body,{order:integer,product:integer,qty:range(1,1000),unitPrice:range(0,1000000)});
    return idempotent(req,"/lines",b,()=>{
      const d=target(b.order,a),product=db.prepare("SELECT price FROM product WHERE id=?").get(b.product);
      if(!product)fail(404,"MISSING_TARGET");
      if(d.owner!==a.id||d.state!=="PLACED"||d.reserved||d.total||product.price!==b.unitPrice)fail(403,"FORBIDDEN");
      const r=db.prepare('INSERT INTO order_line("order",product,qty,unitPrice) VALUES(?,?,?,?)').run(b.order,b.product,b.qty,b.unitPrice);
      return {id:Number(r.lastInsertRowid)};
    });
  }
  products(req){
    const a=req.actor,id=param(req.query.id);
    return db.prepare("SELECT id,sku,stock,price,CASE WHEN ?='STAFF' THEN cost ELSE NULL END cost FROM product WHERE (? IS NULL OR id=?) ORDER BY id").all(a.role,id,id);
  }
  receive(req){
    const a=req.actor,id=param(req.params.id),b=payload(req.body,{qty:range(1,100000)});
    return idempotent(req,"/products/"+id+"/receive",b,()=>{
      if(a.role!=="STAFF")fail(403,"FORBIDDEN");
      if(db.prepare("UPDATE product SET stock=stock+? WHERE id=?").run(b.qty,id).changes!==1)fail(404,"MISSING_TARGET");
      return {id};
    });
  }
  internal(req){fail(404,"NOT_EXPOSED")}
  receipt(req){
    const old=db.prepare("SELECT result FROM receipt WHERE actor=? AND key=?").get(req.actor.id,req.params.key);
    if(!old)fail(404,"MISSING_TARGET");
    return {committed:true,result:JSON.parse(old.result)};
  }
}
Controller()(StorefrontController);UseGuards(PrincipalGuard)(StorefrontController);
for(const [method,decorator,route] of [
  ["checkout",Post,"checkout"],["probe",Post,"probe-json"],["payment",Post,"payment-callback"],
  ["directPay",Post,"orders/:id/pay"],["ship",Post,"orders/:id/ship"],["cancel",Post,"orders/:id/cancel"],
  ["orders",Get,"orders"],["empty",Post,"orders"],["lines",Get,"lines"],["addLine",Post,"lines"],
  ["products",Get,"products"],["receive",Post,"products/:id/receive"],["internal",Post,"internal/:action"],["receipt",Get,"fixture-receipts/:key"]
]){
  const target=StorefrontController.prototype,descriptor=Object.getOwnPropertyDescriptor(target,method);
  Req()(target,method,0);decorator(route)(target,method,descriptor);HttpCode(200)(target,method,descriptor);
}
class StorefrontModule{}
Module({controllers:[StorefrontController],providers:[PrincipalGuard]})(StorefrontModule);
(async()=>{
  const app=await NestFactory.create(StorefrontModule,new ExpressAdapter(),{logger:false,abortOnError:false});
  await app.listen(0,"127.0.0.1");
  console.log(JSON.stringify({port:app.getHttpServer().address().port,sqlite:db.prepare("SELECT sqlite_version() version").get().version,foreign_keys:db.prepare("PRAGMA foreign_keys").get().foreign_keys}));
  let stopping=false;async function close(){if(stopping)return;stopping=true;await app.close();db.close();process.exit(0)}
  process.on("SIGTERM",close);process.on("SIGINT",close);
})().catch(e=>{console.error(e);db.close();process.exitCode=1});
