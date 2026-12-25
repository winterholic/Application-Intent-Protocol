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
CREATE TABLE member(id INTEGER PRIMARY KEY,name TEXT NOT NULL,role TEXT NOT NULL);
CREATE TABLE board(id INTEGER PRIMARY KEY,name TEXT NOT NULL);
CREATE TABLE post(id INTEGER PRIMARY KEY,board INTEGER NOT NULL REFERENCES board(id),author INTEGER NOT NULL REFERENCES member(id),title TEXT NOT NULL,body TEXT NOT NULL,status TEXT NOT NULL CHECK(status IN ('DRAFT','PUBLISHED','HIDDEN')),views INTEGER NOT NULL CHECK(views>=0),version INTEGER NOT NULL CHECK(version>=0),published INTEGER NOT NULL CHECK(published IN (0,1)));
CREATE TABLE comment(id INTEGER PRIMARY KEY,post INTEGER NOT NULL REFERENCES post(id),author INTEGER NOT NULL REFERENCES member(id),body TEXT NOT NULL,hidden INTEGER NOT NULL CHECK(hidden IN (0,1)));
CREATE TABLE reaction(id INTEGER PRIMARY KEY,post INTEGER NOT NULL REFERENCES post(id),member INTEGER NOT NULL REFERENCES member(id),score INTEGER NOT NULL CHECK(score BETWEEN 1 AND 5),UNIQUE(post,member));
CREATE TABLE view_receipt(actor INTEGER NOT NULL REFERENCES member(id),key TEXT NOT NULL,post INTEGER NOT NULL REFERENCES post(id),PRIMARY KEY(actor,key));
INSERT INTO member VALUES(1,'Mia','USER'),(2,'Noah','USER'),(3,'Mod','MODERATOR');
INSERT INTO board VALUES(1,'General'),(2,'Tech');
`);
const principals=new Map([["Bearer fixture:mia",1],["Bearer fixture:noah",2],["Bearer fixture:mod",3]]);
const fail=(status,code)=>{throw new HttpException({detail:{code}},status)};
const requireAuth=a=>{if(a.id===null)fail(401,"UNAUTHENTICATED")};
const txn=fn=>{db.exec("BEGIN IMMEDIATE");try{const r=fn();db.exec("COMMIT");return r}catch(e){db.exec("ROLLBACK");throw e}};
const integer=x=>Number.isSafeInteger(x);
const range=(lo,hi)=>x=>integer(x)&&lo<=x&&x<=hi;
const string=x=>typeof x==="string";
const text=max=>x=>string(x)&&x.length>=1&&x.length<=max;
const literal=v=>x=>x===v;
const pub=pk=>!!db.prepare("SELECT 1 FROM post WHERE id=? AND status='PUBLISHED'").get(pk);
const visible=(pk,a)=>db.prepare("SELECT * FROM post WHERE id=? AND (status='PUBLISHED' OR author=? OR ?='MODERATOR')").get(pk,a.id,a.role);
function payload(obj,required){
  if(!obj||typeof obj!=="object"||Array.isArray(obj)||Object.getPrototypeOf(obj)!==Object.prototype)fail(422,"INVALID");
  if(Object.keys(obj).length!==Object.keys(required).length)fail(422,"INVALID");
  for(const [k,fn] of Object.entries(required))if(!Object.hasOwn(obj,k)||!fn(obj[k]))fail(422,"INVALID");
  return obj;
}
function parseIntStrict(value){
  if(typeof value!=="string"||!/^[-+]?\d+$/.test(value)||!integer(Number(value)))fail(422,"INVALID");
  return Number(value);
}
function qint(q,k,def=null){return q[k]===undefined?def:parseIntStrict(q[k])}
class PrincipalGuard{
  canActivate(context){
    const req=context.switchToHttp().getRequest();
    if(req.headers.authorization===undefined){req.actor={id:null,role:null};return true}
    const id=principals.get(req.headers.authorization);
    const actor=id?db.prepare("SELECT id,role FROM member WHERE id=?").get(id):null;
    if(!actor)fail(401,"UNAUTHENTICATED");
    req.actor=actor;return true;
  }
}
class CommunityController{
  posts(req){
    const a=req.actor,q=req.query,limit=qint(q,"limit",20),sort=q.sort??"id",av=qint(q,"after_views"),aid=qint(q,"after_id");
    if(limit<1||limit>20)fail(422,"BUDGET");
    if(!["id","views"].includes(sort))fail(422,"INVALID");
    if((av===null)!==(aid===null)||(aid!==null&&sort!=="views"))fail(422,"BAD_CURSOR");
    let sql="SELECT id,status,views FROM post WHERE (status='PUBLISHED' OR author=? OR ?='MODERATOR')";
    const params=[a.id,a.role];
    for(const [key,col,op] of [["id","id","="],["board","board","="],["min_views","views",">="]]){
      const v=qint(q,key);
      if(v!==null){sql+=" AND "+col+op+"?";params.push(v)}
    }
    if(aid!==null){sql+=" AND (views<? OR (views=? AND id>?))";params.push(av,av,aid)}
    sql+=" ORDER BY "+(sort==="views"?"views DESC,id ASC":"id ASC")+" LIMIT ?";params.push(limit);
    return db.prepare(sql).all(...params);
  }
  createPost(req){
    const a=req.actor;requireAuth(a);
    const b=payload(req.body,{board:integer,author:integer,title:text(200),body:string,status:literal("DRAFT"),views:literal(0),version:literal(0)});
    if(b.author!==a.id)fail(403,"FORBIDDEN");
    return txn(()=>{
      if(!db.prepare("SELECT 1 FROM board WHERE id=?").get(b.board))fail(404,"MISSING_TARGET");
      const r=db.prepare("INSERT INTO post(board,author,title,body,status,views,version,published) VALUES(?,?,?,?,?,?,?,0)").run(b.board,b.author,b.title,b.body,b.status,b.views,b.version);
      return {id:Number(r.lastInsertRowid)};
    });
  }
  transition(req){
    const a=req.actor,action=req.params.action;requireAuth(a);
    const transitions={publish:["DRAFT","PUBLISHED"],hide:["PUBLISHED","HIDDEN"],restore:["HIDDEN","PUBLISHED"]};
    if(!Object.hasOwn(transitions,action))fail(422,"INVALID");
    const {ids}=payload(req.body,{ids:x=>Array.isArray(x)&&x.length>=1&&x.length<=20&&x.every(integer)});
    if(new Set(ids).size!==ids.length||(action==="restore"&&ids.length!==1))fail(422,"INVALID");
    const [old,next]=transitions[action];
    return txn(()=>{
      for(const pk of ids){
        const row=visible(pk,a);
        if(!row)fail(404,"MISSING_TARGET");
        if(action==="publish"&&row.author!==a.id)fail(403,"FORBIDDEN");
        if(action!=="publish"&&a.role!=="MODERATOR")fail(403,"FORBIDDEN");
        if(row.status!==old)fail(409,"INVALID_STATE");
        const r=db.prepare("UPDATE post SET status=?,version=version+1,published=CASE WHEN ?='publish' THEN 1 ELSE published END WHERE id=? AND status=?").run(next,action,pk,old);
        if(r.changes!==1)fail(409,"INVALID_STATE");
      }
      return {affected:ids.length};
    });
  }
  view(req){
    const a=req.actor,id=parseIntStrict(req.params.id),key=req.headers["idempotency-key"];requireAuth(a);
    if(typeof key!=="string"||key.length<1||key.length>100)fail(422,"INVALID");
    return txn(()=>{
      if(!pub(id))fail(404,"MISSING_TARGET");
      const rec=db.prepare("SELECT post FROM view_receipt WHERE actor=? AND key=?").get(a.id,key);
      if(rec){if(rec.post!==id)fail(409,"KEY_CONFLICT");return {id,replayed:true}}
      if(db.prepare("UPDATE post SET views=views+1 WHERE id=? AND status='PUBLISHED'").run(id).changes!==1)fail(409,"INVALID_STATE");
      db.prepare("INSERT INTO view_receipt VALUES(?,?,?)").run(a.id,key,id);
      return {id,replayed:false};
    });
  }
  comments(req){
    const q=req.query,id=qint(q,"post"),limit=qint(q,"limit",100),off=qint(q,"offset",0);
    if(id===null)fail(422,"INVALID");
    if(limit<1||limit>100||off<0||off>200)fail(422,"BUDGET");
    return db.prepare("SELECT c.id,c.body FROM comment c JOIN post p ON p.id=c.post WHERE c.post=? AND c.hidden=0 AND p.status='PUBLISHED' ORDER BY c.id LIMIT ? OFFSET ?").all(id,limit,off);
  }
  createComment(req){
    const a=req.actor;requireAuth(a);
    const b=payload(req.body,{post:integer,author:integer,body:text(2000),hidden:literal(false)});
    return txn(()=>{
      if(b.author!==a.id)fail(403,"FORBIDDEN");
      if(!pub(b.post))fail(404,"MISSING_TARGET");
      const r=db.prepare("INSERT INTO comment(post,author,body,hidden) VALUES(?,?,?,0)").run(b.post,b.author,b.body);
      return {id:Number(r.lastInsertRowid)};
    });
  }
  hideComment(req){
    const a=req.actor,id=parseIntStrict(req.params.id);requireAuth(a);
    return txn(()=>{
      const row=db.prepare("SELECT c.* FROM comment c JOIN post p ON p.id=c.post WHERE c.id=? AND c.hidden=0 AND p.status='PUBLISHED'").get(id);
      if(!row)fail(404,"MISSING_TARGET");
      if(row.author!==a.id&&a.role!=="MODERATOR")fail(403,"FORBIDDEN");
      if(db.prepare("UPDATE comment SET hidden=1 WHERE id=? AND hidden=0").run(id).changes!==1)fail(409,"INVALID_STATE");
      return {id};
    });
  }
  reactions(req){
    const a=req.actor;requireAuth(a);
    const b=payload(req.body,{post:integer,member:integer,score:range(1,5)});
    return txn(()=>{
      if(b.member!==a.id)fail(403,"FORBIDDEN");
      if(!pub(b.post))fail(404,"MISSING_TARGET");
      if(db.prepare("SELECT 1 FROM reaction WHERE post=? AND member=?").get(b.post,b.member))fail(409,"ALREADY_EXISTS");
      const r=db.prepare("INSERT INTO reaction(post,member,score) VALUES(?,?,?)").run(b.post,b.member,b.score);
      return {id:Number(r.lastInsertRowid)};
    });
  }
  detail(req){
    const a=req.actor,id=parseIntStrict(req.params.id),d=visible(id,a);
    if(!d)fail(404,"MISSING_TARGET");
    const commentCount=db.prepare("SELECT count(*) n FROM comment WHERE post=? AND hidden=0").get(id).n;
    let reactionCount=0,scoreSum=null,comments=[];
    if(d.status==="PUBLISHED"){
      reactionCount=db.prepare("SELECT count(*) n FROM reaction WHERE post=?").get(id).n;
      scoreSum=db.prepare("SELECT sum(score) s FROM reaction WHERE post=? AND member=?").get(id,a.id).s;
      comments=db.prepare("SELECT id FROM comment WHERE post=? AND hidden=0 ORDER BY id LIMIT 3").all(id);
    }
    return {id,status:d.status,commentCount,reactionCount,scoreSum,author:db.prepare("SELECT id,name FROM member WHERE id=?").get(d.author),comments};
  }
  boards(){return db.prepare("SELECT b.id,count(p.id) publishedCount FROM board b LEFT JOIN post p ON p.board=b.id AND p.status='PUBLISHED' GROUP BY b.id ORDER BY b.id").all()}
}
Controller()(CommunityController);
UseGuards(PrincipalGuard)(CommunityController);
for(const [method,decorator,route] of [
  ["posts",Get,"posts"],["createPost",Post,"posts"],["transition",Post,"posts/:action"],
  ["view",Post,"posts/:id/view"],["comments",Get,"comments"],["createComment",Post,"comments"],
  ["hideComment",Post,"comments/:id/hide"],["reactions",Post,"reactions"],["detail",Get,"posts/:id/detail"],["boards",Get,"boards"]
]){
  const target=CommunityController.prototype,descriptor=Object.getOwnPropertyDescriptor(target,method);
  Req()(target,method,0);decorator(route)(target,method,descriptor);HttpCode(200)(target,method,descriptor);
}
class CommunityModule{}
Module({controllers:[CommunityController],providers:[PrincipalGuard]})(CommunityModule);
(async()=>{
  const app=await NestFactory.create(CommunityModule,new ExpressAdapter(),{logger:false,abortOnError:false});
  await app.listen(0,"127.0.0.1");
  console.log(JSON.stringify({port:app.getHttpServer().address().port,sqlite:db.prepare("SELECT sqlite_version() version").get().version,foreign_keys:db.prepare("PRAGMA foreign_keys").get().foreign_keys}));
  let stopping=false;
  async function close(){if(stopping)return;stopping=true;await app.close();db.close();process.exit(0)}
  process.on("SIGTERM",close);process.on("SIGINT",close);
})().catch(e=>{console.error(e);db.close();process.exitCode=1});
