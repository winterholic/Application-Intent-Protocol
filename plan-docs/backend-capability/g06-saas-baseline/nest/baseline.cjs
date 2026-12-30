"use strict";
require("reflect-metadata");
const {DatabaseSync}=require("node:sqlite");
const {createHash}=require("node:crypto");
const {Controller,Module,Get,Post,Patch,Req,HttpCode,HttpException,UseGuards}=require("@nestjs/common");
const {NestFactory}=require("@nestjs/core");
const {ExpressAdapter}=require("@nestjs/platform-express");
const {resolve}=require("node:path");
const {existsSync}=require("node:fs");
const file=process.argv[2];
if(!file||existsSync(file)) throw Error("require fresh fixture DB path");
const db=new DatabaseSync(resolve(file));
db.exec(`
PRAGMA foreign_keys=ON;
CREATE TABLE org(id INTEGER PRIMARY KEY,name TEXT NOT NULL);
CREATE TABLE member(id INTEGER PRIMARY KEY,org INTEGER NOT NULL REFERENCES org(id),name TEXT NOT NULL,email TEXT NOT NULL,role TEXT NOT NULL);
CREATE TABLE project(id INTEGER PRIMARY KEY,org INTEGER NOT NULL REFERENCES org(id),name TEXT NOT NULL,status TEXT NOT NULL,owner INTEGER NOT NULL REFERENCES member(id),version INTEGER NOT NULL);
CREATE TABLE task(id INTEGER PRIMARY KEY,org INTEGER NOT NULL REFERENCES org(id),project INTEGER NOT NULL REFERENCES project(id),title TEXT NOT NULL,description TEXT,assignee INTEGER REFERENCES member(id),creator INTEGER NOT NULL REFERENCES member(id),status TEXT NOT NULL,priority INTEGER NOT NULL CHECK(priority BETWEEN 1 AND 5),version INTEGER NOT NULL);
CREATE TABLE receipt(actor INTEGER REFERENCES member(id),key TEXT NOT NULL,request_digest TEXT NOT NULL,result TEXT NOT NULL,PRIMARY KEY(actor,key));
INSERT INTO org VALUES(1,'Acme'),(2,'Globex');
INSERT INTO member VALUES(1,1,'Alice','alice@acme.test','OWNER'),(2,1,'Bob','bob@acme.test','MEMBER'),(3,1,'Vera','vera@acme.test','VIEWER'),(4,2,'Carol','carol@globex.test','ADMIN'),(5,2,'Dave','dave@globex.test','MEMBER');
INSERT INTO project VALUES(1,2,'Globex roadmap','ACTIVE',4,0);
INSERT INTO task VALUES(1,2,1,'globex-secret-task','confidential',5,4,'TODO',3,0);
`);
const principals=new Map(["alice","bob","vera","carol","dave"].map((n,i)=>["Bearer fixture:"+n,i+1]));
const admin=a=>["OWNER","ADMIN"].includes(a.role);
const fail=(status,code)=>{throw new HttpException({detail:{code}},status)};
const writer=a=>{if(!admin(a)&&a.role!=="MEMBER")fail(403,"FORBIDDEN")};
const visibleMember=(a,id)=>!!db.prepare("SELECT id FROM member WHERE id=? AND org=?").get(id,a.org);
const txn=fn=>{db.exec("BEGIN IMMEDIATE");try{const result=fn();db.exec("COMMIT");return result}catch(e){db.exec("ROLLBACK");throw e}};
const integer=x=>Number.isSafeInteger(x);
const range=(lo,hi)=>x=>integer(x)&&lo<=x&&x<=hi;
const string=x=>typeof x==="string";
const text=max=>x=>string(x)&&x.length>=1&&x.length<=max;
const optional=fn=>x=>x===null||fn(x);
const literal=v=>x=>x===v;
function payload(obj,required,extras={}){
  if(!obj||typeof obj!=="object"||Array.isArray(obj)||Object.getPrototypeOf(obj)!==Object.prototype)fail(422,"INVALID");
  for(const k of Object.keys(required))if(!Object.hasOwn(obj,k))fail(422,"INVALID");
  for(const [k,v] of Object.entries(obj)){const fn=Object.hasOwn(required,k)?required[k]:(Object.hasOwn(extras,k)?extras[k]:null);if(!fn||!fn(v))fail(422,"INVALID")}
  return obj;
}
class PrincipalGuard {
  canActivate(context){
    const req=context.switchToHttp().getRequest();
    const id=principals.get(req.headers.authorization);
    const actor=id?db.prepare("SELECT id,org,role FROM member WHERE id=?").get(id):null;
    if(!actor)fail(401,"UNAUTHENTICATED");
    req.actor=actor;return true;
  }
}
class FixtureController{
  orgs(req){return db.prepare("SELECT id,name FROM org WHERE id=? ORDER BY id").all(req.actor.org)}
  users(req){
    const a=req.actor;
    return db.prepare("SELECT id,name,CASE WHEN id=? OR ? THEN email ELSE NULL END email FROM member WHERE org=? ORDER BY id").all(a.id,admin(a)?1:0,a.org);
  }
  tasks(req){
    const id=req.query.task_id===undefined?null:Number(req.query.task_id);
    if(id!==null&&(!integer(id)||typeof req.query.task_id!=="string"||!/^[-+]?\d+$/.test(req.query.task_id))) fail(422,"INVALID");
    return db.prepare("SELECT id,title,description,assignee,priority,version FROM task WHERE org=? AND (? IS NULL OR id=?) ORDER BY id").all(req.actor.org,id,id);
  }
  projects(req){
    const b=payload(req.body,{org:integer,name:text(100),owner:integer,status:literal("ACTIVE"),version:literal(0)}),a=req.actor;
    return txn(()=>{
      if(!admin(a)||b.org!==a.org||b.owner!==a.id)fail(403,"FORBIDDEN");
      const r=db.prepare("INSERT INTO project(org,name,status,owner,version) VALUES(?,?,?,?,?)").run(b.org,b.name,b.status,b.owner,b.version);
      return {id:Number(r.lastInsertRowid)};
    });
  }
  createTask(req){
    const b=payload(req.body,{org:integer,project:integer,title:text(200),creator:integer,status:literal("TODO"),priority:range(1,5),version:literal(0)},
                          {description:optional(string),assignee:optional(integer)}),a=req.actor;
    return txn(()=>{
      writer(a);
      if(b.org!==a.org||b.creator!==a.id)fail(403,"FORBIDDEN");
      if(!db.prepare("SELECT id FROM project WHERE id=? AND org=?").get(b.project,a.org))fail(404,"MISSING_TARGET");
      if(b.assignee!=null&&!visibleMember(a,b.assignee))fail(404,"MISSING_TARGET");
      const r=db.prepare("INSERT INTO task(org,project,title,description,assignee,creator,status,priority,version) VALUES(?,?,?,?,?,?,?,?,?)")
        .run(b.org,b.project,b.title,b.description??null,b.assignee??null,b.creator,b.status,b.priority,b.version);
      return {id:Number(r.lastInsertRowid)};
    });
  }
  edit(req){
    const id=Number(req.params.id),a=req.actor;
    if(!integer(id)||!/^\d+$/.test(req.params.id))fail(422,"INVALID");
    const {version,...patch}=payload(req.body,{version:range(0,1000000)},{title:text(200),description:optional(string),assignee:optional(integer),priority:range(1,5)});
    const key=req.headers["idempotency-key"];
    if(!Object.keys(patch).length||(key!==undefined&&(!string(key)||key.length<1||key.length>100)))fail(422,"INVALID");
    const sorted=Object.fromEntries(Object.keys(patch).sort().map(k=>[k,patch[k]]));
    const digest=createHash("sha256").update(JSON.stringify([id,version,sorted])).digest("hex");
    return txn(()=>{
      const row=db.prepare("SELECT * FROM task WHERE id=? AND org=?").get(id,a.org);
      if(!row)fail(404,"MISSING_TARGET");
      writer(a);
      if(!admin(a)&&a.id!==row.creator&&a.id!==row.assignee)fail(403,"FORBIDDEN");
      if(patch.assignee!=null&&!visibleMember(a,patch.assignee))fail(404,"MISSING_TARGET");
      if(key){
        const receipt=db.prepare("SELECT request_digest,result FROM receipt WHERE actor=? AND key=?").get(a.id,key);
        if(receipt){if(receipt.request_digest!==digest)fail(409,"KEY_CONFLICT");return {...JSON.parse(receipt.result),replayed:true}}
      }
      if(row.status==="DONE")fail(409,"STATE");
      if(row.version!==version)fail(409,"CONFLICT");
      const vals=["title","description","assignee","priority"].map(k=>Object.hasOwn(patch,k)?patch[k]:row[k]);
      const affected=db.prepare("UPDATE task SET title=?,description=?,assignee=?,priority=?,version=version+1 WHERE id=? AND org=? AND version=?").run(...vals,id,a.org,version);
      if(affected.changes!==1)fail(409,"CONFLICT");
      const result={id,version:version+1,replayed:false};
      if(key)db.prepare("INSERT INTO receipt VALUES(?,?,?,?)").run(a.id,key,digest,JSON.stringify(result));
      return result;
    });
  }
}
// Nest's actual decorators, applied in JS without a transpiler.
Controller()(FixtureController);
UseGuards(PrincipalGuard)(FixtureController);
for(const [method,decorator,route] of [
  ["orgs",Get,"orgs"],["users",Get,"users"],["tasks",Get,"tasks"],
  ["projects",Post,"projects"],["createTask",Post,"tasks"],["edit",Patch,"tasks/:id"]
]){
  const target=FixtureController.prototype,descriptor=Object.getOwnPropertyDescriptor(target,method);
  Req()(target,method,0);decorator(route)(target,method,descriptor);HttpCode(200)(target,method,descriptor);
}
class FixtureModule{}
Module({controllers:[FixtureController],providers:[PrincipalGuard]})(FixtureModule);
(async()=>{
  const app=await NestFactory.create(FixtureModule,new ExpressAdapter(),{logger:false,abortOnError:false});
  await app.listen(0,"127.0.0.1");
  console.log(JSON.stringify({port:app.getHttpServer().address().port,sqlite:db.prepare("SELECT sqlite_version() version").get().version}));
  let stopping=false;
  async function close(){if(stopping)return;stopping=true;await app.close();db.close();process.exit(0)}
  process.on("SIGTERM",close);process.on("SIGINT",close);
})().catch(e=>{console.error(e);db.close();process.exitCode=1});
