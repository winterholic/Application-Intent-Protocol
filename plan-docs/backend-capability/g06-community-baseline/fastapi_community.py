"""Independent synthetic FastAPI/SQLite community adapter. Restricted normalized REST fixture."""
from contextlib import contextmanager
from threading import RLock
import sqlite3
from typing import Annotated,Literal
from fastapi import FastAPI,Depends,Header,HTTPException
from pydantic import BaseModel,ConfigDict,Field

PRINCIPALS={"Bearer fixture:mia":1,"Bearer fixture:noah":2,"Bearer fixture:mod":3}
def fail(status,code):raise HTTPException(status_code=status,detail={"code":code})
class Strict(BaseModel): model_config=ConfigDict(extra="forbid",strict=True)
class Draft(Strict):
    board:int;author:int;title:Annotated[str,Field(min_length=1,max_length=200)];body:str
    status:Literal["DRAFT"];views:Literal[0];version:Literal[0]
class Ids(Strict):
    ids:Annotated[list[int],Field(min_length=1,max_length=20)]
class Comment(Strict):
    post:int;author:int;body:Annotated[str,Field(min_length=1,max_length=2000)];hidden:Literal[False]
class Reaction(Strict):
    post:int;member:int;score:Annotated[int,Field(ge=1,le=5)]

def make_baseline():
    db=sqlite3.connect(":memory:",isolation_level=None,check_same_thread=False)
    db.row_factory=sqlite3.Row
    db.executescript("""
      PRAGMA foreign_keys=ON;
      CREATE TABLE member(id INTEGER PRIMARY KEY,name TEXT NOT NULL,role TEXT NOT NULL);
      CREATE TABLE board(id INTEGER PRIMARY KEY,name TEXT NOT NULL);
      CREATE TABLE post(id INTEGER PRIMARY KEY,board INTEGER NOT NULL REFERENCES board(id),author INTEGER NOT NULL REFERENCES member(id),
                        title TEXT NOT NULL,body TEXT NOT NULL,status TEXT NOT NULL CHECK(status IN ('DRAFT','PUBLISHED','HIDDEN')),
                        views INTEGER NOT NULL,version INTEGER NOT NULL,published INTEGER NOT NULL CHECK(published IN (0,1)));
      CREATE TABLE comment(id INTEGER PRIMARY KEY,post INTEGER NOT NULL REFERENCES post(id),author INTEGER NOT NULL REFERENCES member(id),body TEXT NOT NULL,hidden INTEGER NOT NULL CHECK(hidden IN (0,1)));
      CREATE TABLE reaction(id INTEGER PRIMARY KEY,post INTEGER NOT NULL REFERENCES post(id),member INTEGER NOT NULL REFERENCES member(id),score INTEGER NOT NULL CHECK(score BETWEEN 1 AND 5),UNIQUE(post,member));
      CREATE TABLE view_receipt(actor INTEGER NOT NULL REFERENCES member(id),key TEXT NOT NULL,post INTEGER NOT NULL REFERENCES post(id),PRIMARY KEY(actor,key));
      INSERT INTO member VALUES(1,'Mia','USER'),(2,'Noah','USER'),(3,'Mod','MODERATOR');
      INSERT INTO board VALUES(1,'General'),(2,'Tech');
    """)
    app=FastAPI();lock=RLock()
    @contextmanager
    def write():
        with lock:
            db.execute("BEGIN IMMEDIATE")
            try:yield;db.execute("COMMIT")
            except BaseException:db.execute("ROLLBACK");raise
    def principal(authorization:Annotated[str|None,Header()]=None):
        if authorization is None:return {"id":None,"role":None}
        id=PRINCIPALS.get(authorization)
        if id is None:fail(401,"UNAUTHENTICATED")
        with lock: return dict(db.execute("SELECT id,role FROM member WHERE id=?",(id,)).fetchone())
    Actor=Annotated[dict,Depends(principal)]
    def auth(a):
        if a["id"] is None:fail(401,"UNAUTHENTICATED")
    def visible(id,a):
        return db.execute("SELECT * FROM post WHERE id=? AND (status='PUBLISHED' OR author=? OR ?='MODERATOR')",(id,a["id"],a["role"])).fetchone()
    def public(id): return db.execute("SELECT 1 FROM post WHERE id=? AND status='PUBLISHED'",(id,)).fetchone() is not None
    @app.get("/posts")
    def posts(a:Actor,id:int|None=None,board:int|None=None,min_views:int|None=None,sort:Literal["views","id"]="id",limit:int=20,after_views:int|None=None,after_id:int|None=None):
        if not 1<=limit<=20:fail(422,"BUDGET")
        if (after_views is None)!=(after_id is None) or (after_id is not None and sort!="views"):fail(422,"BAD_CURSOR")
        sql="SELECT id,status,views FROM post WHERE (status='PUBLISHED' OR author=? OR ?='MODERATOR')";params=[a["id"],a["role"]]
        for col,v,op in (("id",id,"="),("board",board,"="),("views",min_views,">=")):
            if v is not None:sql+=f" AND {col}{op}?";params.append(v)
        if after_id is not None:sql+=" AND (views<? OR (views=? AND id>?))";params.extend([after_views,after_views,after_id])
        sql+=" ORDER BY "+("views DESC,id ASC" if sort=="views" else "id ASC")+" LIMIT ?";params.append(limit)
        with lock:return [dict(r) for r in db.execute(sql,params)]
    @app.post("/posts")
    def create_post(b:Draft,a:Actor):
        auth(a)
        if b.author!=a["id"]:fail(403,"FORBIDDEN")
        with write():
            if db.execute("SELECT 1 FROM board WHERE id=?",(b.board,)).fetchone() is None:fail(404,"MISSING_TARGET")
            cur=db.execute("INSERT INTO post(board,author,title,body,status,views,version,published) VALUES(?,?,?,?,?,?,?,0)",(b.board,b.author,b.title,b.body,b.status,b.views,b.version))
            return {"id":cur.lastrowid}
    @app.post("/posts/{action}")
    def transition(action:Literal["publish","hide","restore"],b:Ids,a:Actor):
        auth(a)
        if len(b.ids)!=len(set(b.ids)) or (action=="restore" and len(b.ids)!=1):fail(422,"INVALID")
        old,new={"publish":("DRAFT","PUBLISHED"),"hide":("PUBLISHED","HIDDEN"),"restore":("HIDDEN","PUBLISHED")}[action]
        with write():
            for id in b.ids:
                row=visible(id,a)
                if row is None:fail(404,"MISSING_TARGET")
                if action=="publish" and row["author"]!=a["id"]:fail(403,"FORBIDDEN")
                if action!="publish" and a["role"]!="MODERATOR":fail(403,"FORBIDDEN")
                if row["status"]!=old:fail(409,"INVALID_STATE")
                cur=db.execute("UPDATE post SET status=?,version=version+1,published=CASE WHEN ?='publish' THEN 1 ELSE published END WHERE id=? AND status=?",(new,action,id,old))
                if cur.rowcount!=1:fail(409,"INVALID_STATE")
            return {"affected":len(b.ids)}
    @app.post("/posts/{id}/view")
    def view(id:int,a:Actor,idempotency_key:Annotated[str|None,Header()]=None):
        auth(a)
        if idempotency_key is None or not 1<=len(idempotency_key)<=100:fail(422,"INVALID")
        with write():
            if not public(id):fail(404,"MISSING_TARGET")
            receipt=db.execute("SELECT post FROM view_receipt WHERE actor=? AND key=?",(a["id"],idempotency_key)).fetchone()
            if receipt is not None:
                if receipt["post"]!=id:fail(409,"KEY_CONFLICT")
                return {"id":id,"replayed":True}
            cur=db.execute("UPDATE post SET views=views+1 WHERE id=? AND status='PUBLISHED'",(id,))
            if cur.rowcount!=1:fail(409,"INVALID_STATE")
            db.execute("INSERT INTO view_receipt VALUES(?,?,?)",(a["id"],idempotency_key,id))
            return {"id":id,"replayed":False}
    @app.get("/comments")
    def comments(a:Actor,post:int,limit:int=100,offset:int=0):
        if not 1<=limit<=100 or not 0<=offset<=200:fail(422,"BUDGET")
        with lock:return [dict(r) for r in db.execute("SELECT c.id,c.body FROM comment c JOIN post p ON p.id=c.post WHERE c.post=? AND c.hidden=0 AND p.status='PUBLISHED' ORDER BY c.id LIMIT ? OFFSET ?",(post,limit,offset))]
    @app.post("/comments")
    def create_comment(b:Comment,a:Actor):
        auth(a)
        with write():
            if b.author!=a["id"]:fail(403,"FORBIDDEN")
            if not public(b.post):fail(404,"MISSING_TARGET")
            cur=db.execute("INSERT INTO comment(post,author,body,hidden) VALUES(?,?,?,0)",(b.post,b.author,b.body))
            return {"id":cur.lastrowid}
    @app.post("/comments/{id}/hide")
    def hide_comment(id:int,a:Actor):
        auth(a)
        with write():
            row=db.execute("SELECT c.* FROM comment c JOIN post p ON p.id=c.post WHERE c.id=? AND c.hidden=0 AND p.status='PUBLISHED'",(id,)).fetchone()
            if row is None:fail(404,"MISSING_TARGET")
            if row["author"]!=a["id"] and a["role"]!="MODERATOR":fail(403,"FORBIDDEN")
            if db.execute("UPDATE comment SET hidden=1 WHERE id=? AND hidden=0",(id,)).rowcount!=1:fail(409,"INVALID_STATE")
            return {"id":id}
    @app.post("/reactions")
    def create_reaction(b:Reaction,a:Actor):
        auth(a)
        with write():
            if b.member!=a["id"]:fail(403,"FORBIDDEN")
            if not public(b.post):fail(404,"MISSING_TARGET")
            if db.execute("SELECT 1 FROM reaction WHERE post=? AND member=?",(b.post,b.member)).fetchone():fail(409,"ALREADY_EXISTS")
            cur=db.execute("INSERT INTO reaction(post,member,score) VALUES(?,?,?)",(b.post,b.member,b.score))
            return {"id":cur.lastrowid}
    @app.get("/posts/{id}/detail")
    def detail(id:int,a:Actor):
        with lock:
            row=visible(id,a)
            if row is None:fail(404,"MISSING_TARGET")
            c=db.execute("SELECT count(*) FROM comment WHERE post=? AND hidden=0",(id,)).fetchone()[0]
            reactions,score=0,None;children=[]
            if row["status"]=="PUBLISHED":
                reactions=db.execute("SELECT count(*) FROM reaction WHERE post=?",(id,)).fetchone()[0]
                score=db.execute("SELECT sum(score) FROM reaction WHERE post=? AND member=?",(id,a["id"])).fetchone()[0]
                children=[dict(r) for r in db.execute("SELECT id FROM comment WHERE post=? AND hidden=0 ORDER BY id LIMIT 3",(id,))]
            author=dict(db.execute("SELECT id,name FROM member WHERE id=?",(row["author"],)).fetchone())
            return {"id":id,"status":row["status"],"commentCount":c,"reactionCount":reactions,"scoreSum":score,"author":author,"comments":children}
    @app.get("/boards")
    def boards(a:Actor):
        with lock:return [dict(r) for r in db.execute("SELECT b.id,count(p.id) publishedCount FROM board b LEFT JOIN post p ON p.board=b.id AND p.status='PUBLISHED' GROUP BY b.id ORDER BY b.id")]
    def oracle():
        with lock:
            s={}
            for table,key in (("member","members"),("board","boards"),("post","posts"),("comment","comments"),("reaction","reactions"),("view_receipt","view_receipts")):
                order="rowid" if table=="view_receipt" else "id"
                s[key]=[dict(r) for r in db.execute("SELECT * FROM "+table+" ORDER BY "+order)]
            return s
    return app,oracle,db.close
