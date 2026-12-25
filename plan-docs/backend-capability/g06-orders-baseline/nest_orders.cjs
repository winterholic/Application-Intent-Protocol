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
if(!file||existsSync(file))throw Error("require fresh fixture DB path");
const db=new DatabaseSync(resolve(file));
db.exec(`
PRAGMA foreign_keys=ON;
CREATE TABLE member(id INTEGER PRIMARY KEY,name TEXT NOT NULL);
CREATE TABLE product(id INTEGER PRIMARY KEY,sku TEXT NOT NULL UNIQUE,stock INTEGER NOT NULL CHECK(stock>=0),price INTEGER NOT NULL);
CREATE TABLE "order"(id INTEGER PRIMARY KEY AUTOINCREMENT,owner INTEGER NOT NULL REFERENCES member(id),total INTEGER NOT NULL CHECK(total>=0),placed INTEGER NOT NULL CHECK(placed=1));
CREATE TABLE order_line(id INTEGER PRIMARY KEY AUTOINCREMENT,"order" INTEGER NOT NULL REFERENCES "order"(id),product INTEGER NOT NULL REFERENCES product(id),qty INTEGER NOT NULL CHECK(qty BETWEEN 1 AND 1000),unitPrice INTEGER NOT NULL);
CREATE TABLE receipt(actor INTEGER NOT NULL REFERENCES member(id),key TEXT NOT NULL,request_digest TEXT NOT NULL,result TEXT NOT NULL,PRIMARY KEY(actor,key));
INSERT INTO member VALUES(1,'Olga'),(2,'Pavel');
INSERT INTO product VALUES(1,'A',10,200),(2,'B',5,50),(3,'C',5,10),(4,'D',3,10),(5,'E',4,10),(6,'F',4,10),(7,'G',4,10);
`);
const principals=new Map([["Bearer fixture:olga",1],["Bearer fixture:pavel",2]]);
const fail=(s,c)=>{throw new HttpException({detail:{code:c}},s)};
const txn=fn=>{db.exec("BEGIN IMMEDIATE");try{const r=fn();db.exec("COMMIT");return r}catch(e){db.exec("ROLLBACK");throw e}};
const integer=x=>Number.isSafeInteger(x);
const range=(lo,hi)=>x=>integer(x)&&lo<=x&&x<=hi;
const literal=v=>x=>x===v;
function valid(obj,fields){
  if(!obj||typeof obj!=="object"||Array.isArray(obj)||Object.getPrototypeOf(obj)!==Object.prototype)fail(422,"INVALID");
  if(Object.keys(obj).length!==Object.keys(fields).length)fail(422,"INVALID");
  for(const [k,fn] of Object.entries(fields))if(!Object.hasOwn(obj,k)||!fn(obj[k]))fail(422,"INVALID");
  return true;
}
function parse(b){
  valid(b,{atomic:x=>Array.isArray(x)&&x.length>=1&&x.length<=20});
  for(const op of b.atomic){
    if(!op||typeof op!=="object"||Array.isArray(op))fail(422,"INVALID");
    if(op.create==="Order")valid(op,{create:literal("Order"),values:x=>valid(x,{owner:integer,total:range(0,1000000000),placed:literal(true)})});
    else if(op.create==="OrderLine")valid(op,{create:literal("OrderLine"),values:x=>valid(x,{product:integer,qty:range(1,1000),unitPrice:range(0,1000000)}),refs:x=>valid(x,{order:y=>valid(y,{created:range(0,1000000)})})});
    else if(op.apply==="Product.take")valid(op,{apply:literal("Product.take"),target:x=>valid(x,{ids:y=>Array.isArray(y)&&y.length===1&&integer(y[0])}),input:x=>valid(x,{qty:range(1,1000)})});
    else fail(422,"INVALID");
  }
  return b;
}
// Common fixture uses recursively sorted JSON; pretty mode matches Python's exact receipt text.
function stable(x,pretty=false){
  const sep=pretty?", ":",",colon=pretty?": ":":";
  if(Array.isArray(x))return "["+x.map(v=>stable(v,pretty)).join(sep)+"]";
  if(x!==null&&typeof x==="object")return "{"+Object.keys(x).sort().map(k=>JSON.stringify(k)+colon+stable(x[k],pretty)).join(sep)+"}";
  return JSON.stringify(x);
}
class PrincipalGuard{
  canActivate(context){
    const req=context.switchToHttp().getRequest(),a=principals.get(req.headers.authorization);
    if(!a)fail(401,"UNAUTHENTICATED");
    req.actor=a;return true;
  }
}
class OrdersController{
  products(req){return db.prepare("SELECT * FROM product ORDER BY id").all()}
  orders(req){return db.prepare('SELECT id,total,placed FROM "order" WHERE owner=? ORDER BY id').all(req.actor)}
  lines(req){
    const id=req.query.order;
    if(typeof id!=="string"||!/^[-+]?\d+$/.test(id)||!integer(Number(id)))fail(422,"INVALID");
    return db.prepare('SELECT l.id,l.product,l.qty,l.unitPrice FROM order_line l JOIN "order" o ON l."order"=o.id WHERE o.id=? AND o.owner=? ORDER BY l.id').all(Number(id),req.actor);
  }
  bundle(req){
    const a=req.actor,key=req.headers["idempotency-key"];
    if(typeof key!=="string"||key.length<1||key.length>100)fail(422,"INVALID");
    const b=parse(req.body),dg=createHash("sha256").update(stable(b)).digest("hex");
    return txn(()=>{
      const old=db.prepare("SELECT request_digest,result FROM receipt WHERE actor=? AND key=?").get(a,key);
      if(old){if(old.request_digest!==dg)fail(409,"KEY_CONFLICT");return {...JSON.parse(old.result),replayed:true}}
      const created=[];
      for(const op of b.atomic){
        if(op.create==="Order"){
          // Intentionally preserve source target-A caller-total acceptance.
          const v=op.values;if(v.owner!==a)fail(403,"FORBIDDEN");
          const r=db.prepare('INSERT INTO "order"(owner,total,placed) VALUES(?,?,1)').run(a,v.total);
          created.push({resource:"Order",id:Number(r.lastInsertRowid)});
        }else if(op.create==="OrderLine"){
          const v=op.values,ref=op.refs.order.created;
          if(ref>=created.length||created[ref].resource!=="Order")fail(422,"INVALID");
          const oid=created[ref].id;
          if(!db.prepare('SELECT 1 FROM "order" WHERE id=? AND owner=?').get(oid,a))fail(403,"FORBIDDEN");
          const p=db.prepare("SELECT price FROM product WHERE id=?").get(v.product);
          if(!p)fail(404,"MISSING_TARGET");
          if(p.price!==v.unitPrice)fail(403,"FORBIDDEN");
          const r=db.prepare('INSERT INTO order_line("order",product,qty,unitPrice) VALUES(?,?,?,?)').run(oid,v.product,v.qty,v.unitPrice);
          created.push({resource:"OrderLine",id:Number(r.lastInsertRowid)});
        }else{
          const id=op.target.ids[0],q=op.input.qty;
          if(!db.prepare("SELECT 1 FROM product WHERE id=?").get(id))fail(404,"MISSING_TARGET");
          if(db.prepare("UPDATE product SET stock=stock-? WHERE id=? AND stock>=?").run(q,id,q).changes!==1)fail(409,"INVALID_STATE");
        }
      }
      const result={created,replayed:false};
      db.prepare("INSERT INTO receipt VALUES(?,?,?,?)").run(a,key,dg,stable(result,true));
      return result;
    });
  }
}
Controller()(OrdersController);UseGuards(PrincipalGuard)(OrdersController);
for(const [method,decorator,route] of [["products",Get,"products"],["orders",Get,"orders"],["lines",Get,"lines"],["bundle",Post,"bundle"]]){
  const target=OrdersController.prototype,descriptor=Object.getOwnPropertyDescriptor(target,method);
  Req()(target,method,0);decorator(route)(target,method,descriptor);HttpCode(200)(target,method,descriptor);
}
class OrdersModule{}
Module({controllers:[OrdersController],providers:[PrincipalGuard]})(OrdersModule);
(async()=>{
  const app=await NestFactory.create(OrdersModule,new ExpressAdapter(),{logger:false,abortOnError:false});
  await app.listen(0,"127.0.0.1");
  console.log(JSON.stringify({port:app.getHttpServer().address().port,sqlite:db.prepare("SELECT sqlite_version() version").get().version,foreign_keys:db.prepare("PRAGMA foreign_keys").get().foreign_keys}));
  let stopping=false;async function close(){if(stopping)return;stopping=true;await app.close();db.close();process.exit(0)}
  process.on("SIGTERM",close);process.on("SIGINT",close);
})().catch(e=>{console.error(e);db.close();process.exitCode=1});
