"use strict";
require("reflect-metadata");
const {DatabaseSync}=require("node:sqlite");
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
CREATE TABLE user(id INTEGER PRIMARY KEY AUTOINCREMENT,name TEXT NOT NULL,email TEXT NOT NULL);
CREATE TABLE org(id INTEGER PRIMARY KEY AUTOINCREMENT,name TEXT NOT NULL);
CREATE TABLE membership(id INTEGER PRIMARY KEY AUTOINCREMENT,org INTEGER NOT NULL REFERENCES org(id),user INTEGER NOT NULL REFERENCES user(id),role TEXT NOT NULL CHECK(role IN ('OWNER','ADMIN','MEMBER')),UNIQUE(org,user));
CREATE TABLE doc(id INTEGER PRIMARY KEY AUTOINCREMENT,org INTEGER NOT NULL REFERENCES org(id),owner INTEGER NOT NULL REFERENCES user(id),title TEXT NOT NULL,body TEXT NOT NULL,internalNote TEXT,state TEXT NOT NULL CHECK(state IN ('DRAFT','PUBLISHED')),version INTEGER NOT NULL CHECK(version>=0));
CREATE TABLE doc_share(id INTEGER PRIMARY KEY AUTOINCREMENT,doc INTEGER NOT NULL REFERENCES doc(id),grantee INTEGER NOT NULL REFERENCES user(id),"grant" TEXT NOT NULL CHECK("grant" IN ('VIEW','EDIT')),UNIQUE(doc,grantee));
INSERT INTO user(name,email) VALUES('Ann','ann@example.test'),('Ben','ben@example.test'),('Cat','cat@example.test'),('Dan','dan@example.test'),('Eve','eve@example.test'),('Fay','fay@example.test');
INSERT INTO org(name) VALUES('Acme'),('Beta');
INSERT INTO membership(org,user,role) VALUES(1,1,'OWNER'),(1,3,'ADMIN'),(1,2,'MEMBER'),(1,6,'MEMBER'),(2,4,'OWNER'),(2,1,'MEMBER'),(2,5,'MEMBER');
INSERT INTO doc(org,owner,title,body,internalNote,state,version) VALUES(2,4,'beta-draft','only dan and beta admins','beta-secret-note','DRAFT',0),(2,4,'beta-public','all beta members','beta-public-note','PUBLISHED',0);
`);
const principals=new Map(["ann","ben","cat","dan","eve","fay"].map((n,i)=>["Bearer fixture:"+n,i+1]));
const fail=(s,c)=>{throw new HttpException({detail:{code:c}},s)};
const txn=fn=>{db.exec("BEGIN IMMEDIATE");try{const r=fn();db.exec("COMMIT");return r}catch(e){db.exec("ROLLBACK");throw e}};
const role=(org,a)=>db.prepare("SELECT role FROM membership WHERE org=? AND user=?").get(org,a)?.role??null;
const admin=(org,a)=>["OWNER","ADMIN"].includes(role(org,a));
const ownerAdmin=(d,a)=>d.owner===a||admin(d.org,a);
const grant=(d,a)=>db.prepare('SELECT "grant" FROM doc_share WHERE doc=? AND grantee=?').get(d.id,a)?.grant??null;
const canRead=(d,a)=>ownerAdmin(d,a)||(role(d.org,a)!==null&&(d.state==="PUBLISHED"||grant(d,a)!==null));
const canEdit=(d,a)=>ownerAdmin(d,a)||(role(d.org,a)!==null&&grant(d,a)==="EDIT");
const rawDoc=id=>db.prepare("SELECT * FROM doc WHERE id=?").get(id);
const visibleDoc=(id,a)=>{const d=rawDoc(id);if(!d||!canRead(d,a))fail(404,"MISSING_TARGET");return d};
const visibleShare=(s,d,a)=>ownerAdmin(d,a)||(s.grantee===a&&role(d.org,a)!==null);
const editorCount=d=>db.prepare('SELECT count(*) n FROM doc_share WHERE doc=? AND "grant"=?').get(d.id,"EDIT").n;
const integer=x=>Number.isSafeInteger(x);
const range=(lo,hi)=>x=>integer(x)&&lo<=x&&x<=hi;
const text=(max,min=1)=>x=>typeof x==="string"&&x.length>=min&&x.length<=max;
const nullable=fn=>x=>x===null||fn(x);
const literal=v=>x=>x===v;
const choice=(...vs)=>x=>vs.includes(x);
function payload(obj,required,optional={}){
  if(!obj||typeof obj!=="object"||Array.isArray(obj)||Object.getPrototypeOf(obj)!==Object.prototype)fail(422,"INVALID");
  for(const k of Object.keys(required))if(!Object.hasOwn(obj,k))fail(422,"INVALID");
  for(const [k,v] of Object.entries(obj)){
    const fn=Object.hasOwn(required,k)?required[k]:(Object.hasOwn(optional,k)?optional[k]:null);
    if(!fn||!fn(v))fail(422,"INVALID");
  }
  return obj;
}
function param(value,defaultValue=null){
  if(value===undefined)return defaultValue;
  if(typeof value!=="string"||!/^[-+]?\d+$/.test(value)||!integer(Number(value)))fail(422,"INVALID");
  return Number(value);
}
class PrincipalGuard{
  canActivate(context){
    const req=context.switchToHttp().getRequest(),id=principals.get(req.headers.authorization);
    if(!id||!db.prepare("SELECT 1 FROM user WHERE id=?").get(id))fail(401,"UNAUTHENTICATED");
    req.actor=id;return true;
  }
}
class TeamdocsController{
  orgs(req){return db.prepare("SELECT o.id,o.name FROM org o JOIN membership m ON m.org=o.id WHERE m.user=? ORDER BY o.id").all(req.actor)}
  users(req){return db.prepare("SELECT id,CASE WHEN id=? THEN email ELSE NULL END email FROM user ORDER BY id").all(req.actor)}
  createMembership(req){
    const a=req.actor,b=payload(req.body,{org:integer,user:integer,role:choice("OWNER","ADMIN","MEMBER")});
    return txn(()=>{
      if(!admin(b.org,a)||b.role!=="MEMBER")fail(403,"FORBIDDEN");
      if(!db.prepare("SELECT 1 FROM user WHERE id=?").get(b.user))fail(404,"MISSING_TARGET");
      if(role(b.org,b.user)!==null)fail(409,"ALREADY_EXISTS");
      const r=db.prepare("INSERT INTO membership(org,user,role) VALUES(?,?,?)").run(b.org,b.user,b.role);
      return {id:Number(r.lastInsertRowid)};
    });
  }
  membership(req){
    const a=req.actor,id=param(req.params.id),action=req.params.action;
    return txn(()=>{
      const m=db.prepare("SELECT * FROM membership WHERE id=?").get(id);
      if(!m||(m.user!==a&&!admin(m.org,a)))fail(404,"MISSING_TARGET");
      if(action==="promote"){
        if(role(m.org,a)!=="OWNER")fail(403,"FORBIDDEN");
        if(m.role!=="MEMBER")fail(409,"INVALID_STATE");
        if(db.prepare("UPDATE membership SET role='ADMIN' WHERE id=? AND role='MEMBER'").run(id).changes!==1)fail(409,"INVALID_STATE");
      }else if(action==="leave"){
        if(m.user!==a)fail(403,"FORBIDDEN");
        if(!["MEMBER","ADMIN"].includes(m.role))fail(409,"INVALID_STATE");
        db.prepare("DELETE FROM membership WHERE id=?").run(id);
      }else if(action==="remove"){
        if(!admin(m.org,a))fail(403,"FORBIDDEN");
        if(m.role!=="MEMBER")fail(409,"INVALID_STATE");
        db.prepare("DELETE FROM membership WHERE id=?").run(id);
      }else fail(422,"INVALID");
      return {id};
    });
  }
  docs(req){
    const a=req.actor,id=param(req.query.id);
    return db.prepare("SELECT * FROM doc WHERE (? IS NULL OR id=?) ORDER BY id").all(id,id).filter(d=>canRead(d,a)).map(d=>({...d,internalNote:ownerAdmin(d,a)?d.internalNote:null,editorCount:editorCount(d)}));
  }
  createDoc(req){
    const a=req.actor,b=payload(req.body,{org:integer,owner:integer,title:text(120),body:text(4000,0),state:literal("DRAFT"),version:literal(0)},{internalNote:nullable(text(500))});
    return txn(()=>{
      if(b.owner!==a||role(b.org,a)===null)fail(403,"FORBIDDEN");
      const r=db.prepare("INSERT INTO doc(org,owner,title,body,internalNote,state,version) VALUES(?,?,?,?,?,?,?)").run(b.org,b.owner,b.title,b.body,b.internalNote??null,b.state,b.version);
      return {id:Number(r.lastInsertRowid)};
    });
  }
  transition(req){
    const a=req.actor,id=param(req.params.id),action=req.params.action;
    return txn(()=>{
      const d=visibleDoc(id,a);
      if(action==="publish"){
        if(!ownerAdmin(d,a))fail(403,"FORBIDDEN");
        if(d.state!=="DRAFT")fail(409,"INVALID_STATE");
        if(db.prepare("UPDATE doc SET state='PUBLISHED',version=version+1 WHERE id=? AND state='DRAFT'").run(id).changes!==1)fail(409,"INVALID_STATE");
      }else if(action==="unpublish"){
        if(!admin(d.org,a))fail(403,"FORBIDDEN");
        if(d.state!=="PUBLISHED")fail(409,"INVALID_STATE");
        if(db.prepare("UPDATE doc SET state='DRAFT',version=version+1 WHERE id=? AND state='PUBLISHED'").run(id).changes!==1)fail(409,"INVALID_STATE");
      }else if(action==="edit"){
        const {version,...patch}=payload(req.body,{version:range(0,1000000)},{title:text(120),body:text(4000,0)});
        if(!Object.keys(patch).length)fail(422,"INVALID");
        if(!canEdit(d,a))fail(403,"FORBIDDEN");
        if(db.prepare("UPDATE doc SET title=?,body=?,version=version+1 WHERE id=? AND version=?").run(patch.title??d.title,patch.body??d.body,id,version).changes!==1)fail(409,"CONFLICT");
      }else if(action==="annotate"){
        const b=payload(req.body,{version:range(0,1000000),internalNote:nullable(text(500))});
        if(!ownerAdmin(d,a))fail(403,"FORBIDDEN");
        if(db.prepare("UPDATE doc SET internalNote=?,version=version+1 WHERE id=? AND version=?").run(b.internalNote,id,b.version).changes!==1)fail(409,"CONFLICT");
      }else fail(422,"INVALID");
      return {id};
    });
  }
  shares(req){
    const a=req.actor,id=param(req.query.doc);
    if(id===null)fail(422,"INVALID");
    const d=rawDoc(id);
    return d?db.prepare("SELECT * FROM doc_share WHERE doc=? ORDER BY id").all(id).filter(s=>visibleShare(s,d,a)):[];
  }
  createShare(req){
    const a=req.actor,b=payload(req.body,{doc:integer,grantee:integer,grant:choice("VIEW","EDIT")});
    return txn(()=>{
      const d=visibleDoc(b.doc,a);
      if(!ownerAdmin(d,a)||b.grantee===a||role(d.org,b.grantee)===null)fail(403,"FORBIDDEN");
      if(grant(d,b.grantee)!==null)fail(409,"ALREADY_EXISTS");
      const r=db.prepare('INSERT INTO doc_share(doc,grantee,"grant") VALUES(?,?,?)').run(d.id,b.grantee,b.grant);
      return {id:Number(r.lastInsertRowid)};
    });
  }
  shareTransition(req){
    const a=req.actor,id=param(req.params.id),action=req.params.action;
    return txn(()=>{
      const s=db.prepare("SELECT * FROM doc_share WHERE id=?").get(id);
      if(!s)fail(404,"MISSING_TARGET");
      const d=rawDoc(s.doc);
      if(!visibleShare(s,d,a))fail(404,"MISSING_TARGET");
      if(!ownerAdmin(d,a))fail(403,"FORBIDDEN");
      if(action==="regrant"){
        const b=payload(req.body,{grant:choice("VIEW","EDIT")});
        db.prepare('UPDATE doc_share SET "grant"=? WHERE id=?').run(b.grant,id);
      }else if(action==="revoke")db.prepare("DELETE FROM doc_share WHERE id=?").run(id);
      else fail(422,"INVALID");
      return {id};
    });
  }
  detail(req){
    const a=req.actor,id=param(req.params.id),d=visibleDoc(id,a);
    return {id,title:d.title,editorCount:editorCount(d),owner:db.prepare("SELECT id,name FROM user WHERE id=?").get(d.owner),shares:db.prepare("SELECT * FROM doc_share WHERE doc=? ORDER BY id").all(id).filter(s=>visibleShare(s,d,a))};
  }
}
Controller()(TeamdocsController);UseGuards(PrincipalGuard)(TeamdocsController);
for(const [method,decorator,route] of [
  ["orgs",Get,"orgs"],["users",Get,"users"],["createMembership",Post,"memberships"],["membership",Post,"memberships/:id/:action"],
  ["docs",Get,"docs"],["createDoc",Post,"docs"],["detail",Get,"docs/:id/detail"],["transition",Post,"docs/:id/:action"],
  ["shares",Get,"shares"],["createShare",Post,"shares"],["shareTransition",Post,"shares/:id/:action"]
]){
  const target=TeamdocsController.prototype,descriptor=Object.getOwnPropertyDescriptor(target,method);
  Req()(target,method,0);decorator(route)(target,method,descriptor);HttpCode(200)(target,method,descriptor);
}
class TeamdocsModule{}
Module({controllers:[TeamdocsController],providers:[PrincipalGuard]})(TeamdocsModule);
(async()=>{
  const app=await NestFactory.create(TeamdocsModule,new ExpressAdapter(),{logger:false,abortOnError:false});
  await app.listen(0,"127.0.0.1");
  console.log(JSON.stringify({port:app.getHttpServer().address().port,sqlite:db.prepare("SELECT sqlite_version() version").get().version,foreign_keys:db.prepare("PRAGMA foreign_keys").get().foreign_keys}));
  let stopping=false;
  async function close(){if(stopping)return;stopping=true;await app.close();db.close();process.exit(0)}
  process.on("SIGTERM",close);process.on("SIGINT",close);
})().catch(e=>{console.error(e);db.close();process.exitCode=1});
