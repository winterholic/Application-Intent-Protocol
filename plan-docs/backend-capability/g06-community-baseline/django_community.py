"""Independent G06 Community Django ORM reference; standalone synthetic fixture."""
import json
from django.conf import settings
if settings.configured:
    raise RuntimeError("standalone fixture requires unconfigured Django settings")
settings.configure(SECRET_KEY="fixture-only-not-a-secret",DATABASES={"default":{"ENGINE":"django.db.backends.sqlite3","NAME":":memory:","OPTIONS":{"transaction_mode":"IMMEDIATE"}}},INSTALLED_APPS=[],ROOT_URLCONF=__name__,ALLOWED_HOSTS=["testserver"],MIDDLEWARE=[],DEBUG=False,DEFAULT_AUTO_FIELD="django.db.models.AutoField")
import django
django.setup()
from django.db import connection,models,transaction
from django.db.models import F,Q,Count,Sum
from django.http import JsonResponse
from django.urls import path

PRINCIPALS={"Bearer fixture:mia":1,"Bearer fixture:noah":2,"Bearer fixture:mod":3}
class Member(models.Model):
    name=models.CharField(max_length=50)
    role=models.CharField(max_length=10)
    class Meta:
        app_label="g06_community"
        db_table="member"
class Board(models.Model):
    name=models.CharField(max_length=50)
    class Meta:
        app_label="g06_community"
        db_table="board"
class Post(models.Model):
    board=models.ForeignKey(Board,on_delete=models.PROTECT,db_column="board")
    author=models.ForeignKey(Member,on_delete=models.PROTECT,db_column="author")
    title=models.CharField(max_length=200)
    body=models.TextField()
    status=models.CharField(max_length=10)
    views=models.PositiveIntegerField()
    version=models.PositiveIntegerField()
    published=models.PositiveIntegerField(default=0)
    class Meta:
        app_label="g06_community"
        db_table="post"
        constraints=[models.CheckConstraint(condition=Q(status__in=["DRAFT","PUBLISHED","HIDDEN"]),name="post_status"),models.CheckConstraint(condition=Q(published__in=[0,1]),name="post_published")]
class Comment(models.Model):
    post=models.ForeignKey(Post,on_delete=models.PROTECT,db_column="post")
    author=models.ForeignKey(Member,on_delete=models.PROTECT,db_column="author")
    body=models.CharField(max_length=2000)
    hidden=models.PositiveIntegerField(default=0)
    class Meta:
        app_label="g06_community"
        db_table="comment"
        constraints=[models.CheckConstraint(condition=Q(hidden__in=[0,1]),name="comment_hidden")]
class Reaction(models.Model):
    post=models.ForeignKey(Post,on_delete=models.PROTECT,db_column="post")
    member=models.ForeignKey(Member,on_delete=models.PROTECT,db_column="member")
    score=models.PositiveIntegerField()
    class Meta:
        app_label="g06_community"
        db_table="reaction"
        constraints=[models.UniqueConstraint(fields=["post","member"],name="reaction_post_member"),models.CheckConstraint(condition=Q(score__gte=1,score__lte=5),name="reaction_score")]
class ViewReceipt(models.Model):
    actor=models.ForeignKey(Member,on_delete=models.PROTECT,db_column="actor")
    key=models.CharField(max_length=100)
    post=models.ForeignKey(Post,on_delete=models.PROTECT,db_column="post")
    class Meta:
        app_label="g06_community"
        db_table="view_receipt"
        constraints=[models.UniqueConstraint(fields=["actor","key"],name="view_actor_key")]

def make_fixture():
    with connection.schema_editor() as editor:
        for m in (Member,Board,Post,Comment,Reaction,ViewReceipt):editor.create_model(m)
    Member.objects.bulk_create([Member(id=1,name="Mia",role="USER"),Member(id=2,name="Noah",role="USER"),Member(id=3,name="Mod",role="MODERATOR")])
    Board.objects.bulk_create([Board(id=1,name="General"),Board(id=2,name="Tech")])
def close_fixture():
    with connection.schema_editor() as editor:
        for m in (ViewReceipt,Reaction,Comment,Post,Board,Member):editor.delete_model(m)
    connection.close()

class Refusal(Exception):
    def __init__(self,status,code):self.status,self.code=status,code
def fail(status,code):raise Refusal(status,code)
def principal(request):
    auth=request.headers.get("Authorization")
    if auth is None:return None
    pk=PRINCIPALS.get(auth)
    a=Member.objects.filter(pk=pk).first() if pk is not None else None
    if a is None:fail(401,"UNAUTHENTICATED")
    return a
def require_auth(a):
    if a is None:fail(401,"UNAUTHENTICATED")
def visible(a):
    if a is None:return Post.objects.filter(status="PUBLISHED")
    if a.role=="MODERATOR":return Post.objects.all()
    return Post.objects.filter(Q(status="PUBLISHED")|Q(author_id=a.id))
def published(pk):return Post.objects.filter(pk=pk,status="PUBLISHED").exists()
def exact_int(x):return type(x) is int
def bounded(lo,hi):return lambda x:exact_int(x) and lo<=x<=hi
def text(maxlen):return lambda x:isinstance(x,str) and 1<=len(x)<=maxlen
def literal(value):return lambda x:type(x) is type(value) and x==value
def payload(request,required,optional=None):
    try:d=json.loads(request.body)
    except (ValueError,UnicodeDecodeError):fail(422,"INVALID")
    optional=optional or {}
    if type(d) is not dict or not set(required)<=set(d) or set(d)-set(required)-set(optional):fail(422,"INVALID")
    for k,v in d.items():
        if not (required[k] if k in required else optional[k])(v):fail(422,"INVALID")
    return d
def param_int(request,key,default=None):
    if key not in request.GET:return default
    try:return int(request.GET[key])
    except ValueError:fail(422,"INVALID")
def posts(request,a):
    if request.method=="GET":
        qs=visible(a)
        for field,key,operator in (("id","id",""),("board_id","board",""),("views","min_views","__gte")):
            v=param_int(request,key)
            if v is not None:qs=qs.filter(**{field+operator:v})
        sort=request.GET.get("sort","id");limit=param_int(request,"limit",20);av=param_int(request,"after_views");aid=param_int(request,"after_id")
        if not 1<=limit<=20:fail(422,"BUDGET")
        if sort not in ("id","views"):fail(422,"INVALID")
        if (av is None)!=(aid is None) or (aid is not None and sort!="views"):fail(422,"BAD_CURSOR")
        if aid is not None:qs=qs.filter(Q(views__lt=av)|Q(views=av,id__gt=aid))
        return list(qs.order_by(*(["-views","id"] if sort=="views" else ["id"])).values("id","status","views")[:limit])
    if request.method!="POST":fail(405,"METHOD")
    require_auth(a)
    d=payload(request,{"board":exact_int,"author":exact_int,"title":text(200),"body":lambda x:isinstance(x,str),"status":literal("DRAFT"),"views":literal(0),"version":literal(0)})
    if d["author"]!=a.id:fail(403,"FORBIDDEN")
    with transaction.atomic():
        if not Board.objects.filter(pk=d["board"]).exists():fail(404,"MISSING_TARGET")
        p=Post.objects.create(board_id=d.pop("board"),author_id=d.pop("author"),published=0,**d)
        return {"id":p.id}
def transition(request,a,action):
    if request.method!="POST":fail(405,"METHOD")
    require_auth(a)
    if action not in ("publish","hide","restore"):fail(422,"INVALID")
    b=payload(request,{"ids":lambda x:type(x) is list and 1<=len(x)<=20 and all(exact_int(i) for i in x)})
    ids=b["ids"]
    if len(ids)!=len(set(ids)) or (action=="restore" and len(ids)!=1):fail(422,"INVALID")
    old,new={"publish":("DRAFT","PUBLISHED"),"hide":("PUBLISHED","HIDDEN"),"restore":("HIDDEN","PUBLISHED")}[action]
    with transaction.atomic():
        for pk in ids:
            scoped=visible(a).filter(pk=pk)
            p=scoped.first()
            if p is None:fail(404,"MISSING_TARGET")
            if action=="publish" and p.author_id!=a.id:fail(403,"FORBIDDEN")
            if action!="publish" and a.role!="MODERATOR":fail(403,"FORBIDDEN")
            if p.status!=old:fail(409,"INVALID_STATE")
            fields={"status":new,"version":F("version")+1}
            if action=="publish":fields["published"]=1
            if scoped.filter(status=old).update(**fields)!=1:fail(409,"INVALID_STATE")
        return {"affected":len(ids)}
def view(request,a,pk):
    if request.method!="POST":fail(405,"METHOD")
    require_auth(a)
    key=request.headers.get("Idempotency-Key")
    if key is None or not 1<=len(key)<=100:fail(422,"INVALID")
    with transaction.atomic():
        scoped=Post.objects.filter(pk=pk,status="PUBLISHED")
        if not scoped.exists():fail(404,"MISSING_TARGET")
        r=ViewReceipt.objects.filter(actor_id=a.id,key=key).first()
        if r is not None:
            if r.post_id!=pk:fail(409,"KEY_CONFLICT")
            return {"id":pk,"replayed":True}
        if scoped.update(views=F("views")+1)!=1:fail(409,"INVALID_STATE")
        ViewReceipt.objects.create(actor_id=a.id,key=key,post_id=pk)
        return {"id":pk,"replayed":False}
def comments(request,a):
    if request.method=="GET":
        pk=param_int(request,"post");limit=param_int(request,"limit",100);offset=param_int(request,"offset",0)
        if pk is None:fail(422,"INVALID")
        if not 1<=limit<=100 or not 0<=offset<=200:fail(422,"BUDGET")
        return list(Comment.objects.filter(post_id=pk,hidden=0,post__status="PUBLISHED").order_by("id").values("id","body")[offset:offset+limit])
    if request.method!="POST":fail(405,"METHOD")
    require_auth(a)
    d=payload(request,{"post":exact_int,"author":exact_int,"body":text(2000),"hidden":literal(False)})
    with transaction.atomic():
        if d["author"]!=a.id:fail(403,"FORBIDDEN")
        if not published(d["post"]):fail(404,"MISSING_TARGET")
        c=Comment.objects.create(post_id=d["post"],author_id=d["author"],body=d["body"],hidden=0)
        return {"id":c.id}
def hide_comment(request,a,pk):
    if request.method!="POST":fail(405,"METHOD")
    require_auth(a)
    with transaction.atomic():
        qs=Comment.objects.filter(pk=pk,hidden=0,post__status="PUBLISHED")
        c=qs.first()
        if c is None:fail(404,"MISSING_TARGET")
        if c.author_id!=a.id and a.role!="MODERATOR":fail(403,"FORBIDDEN")
        if qs.update(hidden=1)!=1:fail(409,"INVALID_STATE")
        return {"id":pk}
def reactions(request,a):
    if request.method!="POST":fail(405,"METHOD")
    require_auth(a)
    b=payload(request,{"post":exact_int,"member":exact_int,"score":bounded(1,5)})
    with transaction.atomic():
        if b["member"]!=a.id:fail(403,"FORBIDDEN")
        if not published(b["post"]):fail(404,"MISSING_TARGET")
        if Reaction.objects.filter(post_id=b["post"],member_id=b["member"]).exists():fail(409,"ALREADY_EXISTS")
        r=Reaction.objects.create(post_id=b["post"],member_id=b["member"],score=b["score"])
        return {"id":r.id}
def detail(request,a,pk):
    if request.method!="GET":fail(405,"METHOD")
    d=visible(a).filter(pk=pk).first()
    if d is None:fail(404,"MISSING_TARGET")
    comment_qs=Comment.objects.filter(post_id=pk,hidden=0)
    count=comment_qs.count()
    react_count,score,children=0,None,[]
    if d.status=="PUBLISHED":
        reaction_qs=Reaction.objects.filter(post_id=pk)
        react_count=reaction_qs.count()
        score=reaction_qs.filter(member_id=a.id if a is not None else None).aggregate(s=Sum("score"))["s"]
        children=list(comment_qs.order_by("id").values("id")[:3])
    author=Member.objects.filter(pk=d.author_id).values("id","name").get()
    return {"id":pk,"status":d.status,"commentCount":count,"reactionCount":react_count,"scoreSum":score,"author":author,"comments":children}
def boards(request,a):
    if request.method!="GET":fail(405,"METHOD")
    # Independent ORM aggregate; no dependency on reverse relations from uninstalled app.
    counts={r["board_id"]:r["n"] for r in Post.objects.filter(status="PUBLISHED").values("board_id").annotate(n=Count("id"))}
    return [{"id":b.id,"publishedCount":counts.get(b.id,0)} for b in Board.objects.order_by("id")]
def wrap(handler):
    def endpoint(request,**kwargs):
        try:return JsonResponse(handler(request,principal(request),**kwargs),safe=False)
        except Refusal as e:return JsonResponse({"detail":{"code":e.code}},status=e.status)
    return endpoint
urlpatterns=[path("posts",wrap(posts)),path("posts/<int:pk>/view",wrap(view)),path("posts/<int:pk>/detail",wrap(detail)),path("posts/<str:action>",wrap(transition)),path("comments",wrap(comments)),path("comments/<int:pk>/hide",wrap(hide_comment)),path("reactions",wrap(reactions)),path("boards",wrap(boards))]

def oracle():
    # Raw driver-state oracle, independent of ORM visibility/filter expressions.
    with connection.cursor() as cur:
        state={}
        for table,key in (("member","members"),("board","boards"),("post","posts"),("comment","comments"),("reaction","reactions")):
            cur.execute("SELECT * FROM "+table+" ORDER BY id")
            cols=[c[0] for c in cur.description];state[key]=[dict(zip(cols,r)) for r in cur.fetchall()]
        cur.execute("SELECT actor,key,post FROM view_receipt ORDER BY id")
        state["view_receipts"]=[dict(zip(("actor","key","post"),r)) for r in cur.fetchall()]
        return state
