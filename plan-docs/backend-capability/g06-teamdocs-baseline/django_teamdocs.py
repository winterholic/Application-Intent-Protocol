"""Actual Django ORM Teamdocs normalized synthetic fixture, standalone process only."""
import json
from django.conf import settings
if settings.configured:raise RuntimeError("standalone fixture requires unconfigured Django settings")
settings.configure(SECRET_KEY="fixture-only-not-a-secret",DATABASES={"default":{"ENGINE":"django.db.backends.sqlite3","NAME":":memory:","OPTIONS":{"transaction_mode":"IMMEDIATE"}}},INSTALLED_APPS=[],ROOT_URLCONF=__name__,ALLOWED_HOSTS=["testserver"],MIDDLEWARE=[],DEBUG=False,DEFAULT_AUTO_FIELD="django.db.models.AutoField")
import django
django.setup()
from django.db import connection,models,transaction
from django.db.models import F,Q,Case,When,Value
from django.http import JsonResponse
from django.urls import path

PRINCIPALS={"Bearer fixture:"+n:i for i,n in enumerate(("ann","ben","cat","dan","eve","fay"),1)}
class User(models.Model):
    name=models.CharField(max_length=50)
    email=models.EmailField()
    class Meta:
        app_label="g06_teamdocs"
        db_table="user"
class Org(models.Model):
    name=models.CharField(max_length=80)
    class Meta:
        app_label="g06_teamdocs"
        db_table="org"
class Membership(models.Model):
    org=models.ForeignKey(Org,on_delete=models.PROTECT,db_column="org")
    user=models.ForeignKey(User,on_delete=models.PROTECT,db_column="user")
    role=models.CharField(max_length=10)
    class Meta:
        app_label="g06_teamdocs"
        db_table="membership"
        constraints=[models.UniqueConstraint(fields=["org","user"],name="membership_org_user"),models.CheckConstraint(condition=Q(role__in=["OWNER","ADMIN","MEMBER"]),name="membership_role")]
class Doc(models.Model):
    org=models.ForeignKey(Org,on_delete=models.PROTECT,db_column="org")
    owner=models.ForeignKey(User,on_delete=models.PROTECT,db_column="owner")
    title=models.CharField(max_length=120)
    body=models.CharField(max_length=4000)
    internalNote=models.CharField(max_length=500,null=True)
    state=models.CharField(max_length=10)
    version=models.PositiveIntegerField()
    class Meta:
        app_label="g06_teamdocs"
        db_table="doc"
        constraints=[models.CheckConstraint(condition=Q(state__in=["DRAFT","PUBLISHED"]),name="doc_state")]
class DocShare(models.Model):
    doc=models.ForeignKey(Doc,on_delete=models.PROTECT,db_column="doc")
    grantee=models.ForeignKey(User,on_delete=models.PROTECT,db_column="grantee")
    grant=models.CharField(max_length=10)
    class Meta:
        app_label="g06_teamdocs"
        db_table="doc_share"
        constraints=[models.UniqueConstraint(fields=["doc","grantee"],name="share_doc_grantee"),models.CheckConstraint(condition=Q(grant__in=["VIEW","EDIT"]),name="share_grant")]

def make_fixture():
    with connection.schema_editor() as e:
        for m in (User,Org,Membership,Doc,DocShare):e.create_model(m)
    User.objects.bulk_create([User(id=i,name=n,email=n.lower()+"@example.test") for i,n in enumerate(["Ann","Ben","Cat","Dan","Eve","Fay"],1)])
    Org.objects.bulk_create([Org(id=1,name="Acme"),Org(id=2,name="Beta")])
    Membership.objects.bulk_create([Membership(id=i,org_id=o,user_id=u,role=r) for i,o,u,r in [(1,1,1,"OWNER"),(2,1,3,"ADMIN"),(3,1,2,"MEMBER"),(4,1,6,"MEMBER"),(5,2,4,"OWNER"),(6,2,1,"MEMBER"),(7,2,5,"MEMBER")]])
    Doc.objects.bulk_create([Doc(id=1,org_id=2,owner_id=4,title="beta-draft",body="only dan and beta admins",internalNote="beta-secret-note",state="DRAFT",version=0),
                             Doc(id=2,org_id=2,owner_id=4,title="beta-public",body="all beta members",internalNote="beta-public-note",state="PUBLISHED",version=0)])
def close_fixture():
    with connection.schema_editor() as e:
        for m in (DocShare,Doc,Membership,Org,User):e.delete_model(m)
    connection.close()
class Refusal(Exception):
    def __init__(self,status,code):self.status,self.code=status,code
def fail(s,c):raise Refusal(s,c)
def principal(request):
    a=PRINCIPALS.get(request.headers.get("Authorization"))
    if a is None:fail(401,"UNAUTHENTICATED")
    return a
def role(org,user):
    return Membership.objects.filter(org_id=org,user_id=user).values_list("role",flat=True).first()
def is_admin(org,a):return role(org,a) in ("OWNER","ADMIN")
def owner_admin(d,a):return d.owner_id==a or is_admin(d.org_id,a)
def grant(d,a):return DocShare.objects.filter(doc_id=d.id,grantee_id=a).values_list("grant",flat=True).first()
def can_read(d,a):return owner_admin(d,a) or (role(d.org_id,a) is not None and (d.state=="PUBLISHED" or grant(d,a) is not None))
def can_edit(d,a):return owner_admin(d,a) or (role(d.org_id,a) is not None and grant(d,a)=="EDIT")
def visible_doc(id,a):
    d=Doc.objects.filter(pk=id).first()
    if d is None or not can_read(d,a):fail(404,"MISSING_TARGET")
    return d
def visible_share(s,d,a):return owner_admin(d,a) or (s.grantee_id==a and role(d.org_id,a) is not None)
def count(d):return DocShare.objects.filter(doc_id=d.id,grant="EDIT").count()
def i(x):return type(x) is int
def range_(a,b):return lambda x:i(x) and a<=x<=b
def text(maxlen,minlen=1):return lambda x:isinstance(x,str) and minlen<=len(x)<=maxlen
def literal(v):return lambda x:type(x) is type(v) and x==v
def nullable(fn):return lambda x:x is None or fn(x)
def choose(*values):return lambda x:x in values
def payload(request,required,optional=None):
    try:b=json.loads(request.body)
    except (ValueError,UnicodeDecodeError):fail(422,"INVALID")
    optional=optional or {}
    if type(b) is not dict or not set(required)<=set(b) or set(b)-set(required)-set(optional):fail(422,"INVALID")
    for k,v in b.items():
        if not (required[k] if k in required else optional[k])(v):fail(422,"INVALID")
    return b
def param_int(request,k,default=None):
    if k not in request.GET:return default
    try:return int(request.GET[k])
    except ValueError:fail(422,"INVALID")
def method(request,wanted):
    if request.method!=wanted:fail(405,"METHOD")
def orgs(request,a):
    method(request,"GET")
    permitted=Membership.objects.filter(user_id=a).values("org_id")
    return list(Org.objects.filter(pk__in=permitted).order_by("id").values("id","name"))
def users(request,a):
    method(request,"GET")
    return [{"id":r["id"],"email":r["visible_email"]} for r in User.objects.order_by("id").annotate(visible_email=Case(When(id=a,then=F("email")),default=Value(None),output_field=models.CharField())).values("id","visible_email")]
def memberships(request,a):
    method(request,"POST")
    b=payload(request,{"org":i,"user":i,"role":choose("OWNER","ADMIN","MEMBER")})
    with transaction.atomic():
        if not is_admin(b["org"],a) or b["role"]!="MEMBER":fail(403,"FORBIDDEN")
        if not User.objects.filter(pk=b["user"]).exists():fail(404,"MISSING_TARGET")
        if role(b["org"],b["user"]) is not None:fail(409,"ALREADY_EXISTS")
        m=Membership.objects.create(org_id=b["org"],user_id=b["user"],role=b["role"])
        return {"id":m.id}
def membership(request,a,id,action):
    method(request,"POST")
    with transaction.atomic():
        qs=Membership.objects.filter(pk=id)
        m=qs.first()
        if m is None or (m.user_id!=a and not is_admin(m.org_id,a)):fail(404,"MISSING_TARGET")
        if action=="promote":
            if role(m.org_id,a)!="OWNER":fail(403,"FORBIDDEN")
            if m.role!="MEMBER":fail(409,"INVALID_STATE")
            if qs.filter(role="MEMBER").update(role="ADMIN")!=1:fail(409,"INVALID_STATE")
        elif action=="leave":
            if m.user_id!=a:fail(403,"FORBIDDEN")
            if m.role not in ("MEMBER","ADMIN"):fail(409,"INVALID_STATE")
            qs.delete()
        elif action=="remove":
            if not is_admin(m.org_id,a):fail(403,"FORBIDDEN")
            if m.role!="MEMBER":fail(409,"INVALID_STATE")
            qs.delete()
        else:fail(422,"INVALID")
        return {"id":id}
def render_doc(d,a):
    return {"id":d.id,"org":d.org_id,"owner":d.owner_id,"title":d.title,"body":d.body,"internalNote":d.internalNote if owner_admin(d,a) else None,"state":d.state,"version":d.version,"editorCount":count(d)}
def docs(request,a):
    if request.method=="GET":
        id=param_int(request,"id")
        qs=Doc.objects.order_by("id")
        if id is not None:qs=qs.filter(pk=id)
        return [render_doc(d,a) for d in qs if can_read(d,a)]
    method(request,"POST")
    b=payload(request,{"org":i,"owner":i,"title":text(120),"body":text(4000,0),"state":literal("DRAFT"),"version":literal(0)},{"internalNote":nullable(text(500))})
    with transaction.atomic():
        if b["owner"]!=a or role(b["org"],a) is None:fail(403,"FORBIDDEN")
        d=Doc.objects.create(org_id=b["org"],owner_id=b["owner"],title=b["title"],body=b["body"],internalNote=b.get("internalNote"),state="DRAFT",version=0)
        return {"id":d.id}
def state_transition(request,a,id,action):
    method(request,"POST")
    with transaction.atomic():
        d=visible_doc(id,a)
        if action=="publish":
            if not owner_admin(d,a):fail(403,"FORBIDDEN")
            old,new="DRAFT","PUBLISHED"
        elif action=="unpublish":
            if not is_admin(d.org_id,a):fail(403,"FORBIDDEN")
            old,new="PUBLISHED","DRAFT"
        else:fail(422,"INVALID")
        if d.state!=old:fail(409,"INVALID_STATE")
        if Doc.objects.filter(pk=id,state=old).update(state=new,version=F("version")+1)!=1:fail(409,"INVALID_STATE")
        return {"id":id}
def edit(request,a,id):
    method(request,"POST")
    b=payload(request,{"version":range_(0,1000000)},{"title":text(120),"body":text(4000,0)})
    version=b.pop("version")
    if not b:fail(422,"INVALID")
    with transaction.atomic():
        d=visible_doc(id,a)
        if not can_edit(d,a):fail(403,"FORBIDDEN")
        if Doc.objects.filter(pk=id,version=version).update(**b,version=F("version")+1)!=1:fail(409,"CONFLICT")
        return {"id":id}
def annotate(request,a,id):
    method(request,"POST")
    b=payload(request,{"version":range_(0,1000000),"internalNote":nullable(text(500))})
    with transaction.atomic():
        d=visible_doc(id,a)
        if not owner_admin(d,a):fail(403,"FORBIDDEN")
        if Doc.objects.filter(pk=id,version=b["version"]).update(internalNote=b["internalNote"],version=F("version")+1)!=1:fail(409,"CONFLICT")
        return {"id":id}
def render_share(s):
    return {"id":s.id,"doc":s.doc_id,"grantee":s.grantee_id,"grant":s.grant}
def shares(request,a):
    if request.method=="GET":
        id=param_int(request,"doc")
        if id is None:fail(422,"INVALID")
        d=Doc.objects.filter(pk=id).first()
        if d is None:return []
        return [render_share(s) for s in DocShare.objects.filter(doc_id=id).order_by("id") if visible_share(s,d,a)]
    method(request,"POST")
    b=payload(request,{"doc":i,"grantee":i,"grant":choose("VIEW","EDIT")})
    with transaction.atomic():
        d=visible_doc(b["doc"],a)
        if not owner_admin(d,a) or b["grantee"]==a or role(d.org_id,b["grantee"]) is None:fail(403,"FORBIDDEN")
        if grant(d,b["grantee"]) is not None:fail(409,"ALREADY_EXISTS")
        s=DocShare.objects.create(doc_id=d.id,grantee_id=b["grantee"],grant=b["grant"])
        return {"id":s.id}
def share_target(id,a):
    s=DocShare.objects.filter(pk=id).first()
    if s is None:fail(404,"MISSING_TARGET")
    d=s.doc
    if not visible_share(s,d,a):fail(404,"MISSING_TARGET")
    if not owner_admin(d,a):fail(403,"FORBIDDEN")
    return s
def regrant(request,a,id):
    method(request,"POST")
    b=payload(request,{"grant":choose("VIEW","EDIT")})
    with transaction.atomic():
        share_target(id,a);DocShare.objects.filter(pk=id).update(grant=b["grant"]);return {"id":id}
def revoke(request,a,id):
    method(request,"POST")
    with transaction.atomic():
        share_target(id,a);DocShare.objects.filter(pk=id).delete();return {"id":id}
def detail(request,a,id):
    method(request,"GET")
    d=visible_doc(id,a)
    children=[render_share(s) for s in DocShare.objects.filter(doc_id=id).order_by("id") if visible_share(s,d,a)]
    owner=User.objects.filter(pk=d.owner_id).values("id","name").get()
    return {"id":d.id,"title":d.title,"editorCount":count(d),"owner":owner,"shares":children}
def wrap(handler):
    def endpoint(request,**kwargs):
        try:return JsonResponse(handler(request,principal(request),**kwargs),safe=False)
        except Refusal as e:return JsonResponse({"detail":{"code":e.code}},status=e.status)
    return endpoint
urlpatterns=[path("orgs",wrap(orgs)),path("users",wrap(users)),path("memberships",wrap(memberships)),path("memberships/<int:id>/<str:action>",wrap(membership)),path("docs",wrap(docs)),path("docs/<int:id>/edit",wrap(edit)),path("docs/<int:id>/annotate",wrap(annotate)),path("docs/<int:id>/detail",wrap(detail)),path("docs/<int:id>/<str:action>",wrap(state_transition)),path("shares",wrap(shares)),path("shares/<int:id>/regrant",wrap(regrant)),path("shares/<int:id>/revoke",wrap(revoke))]
def oracle():
    # Complete raw SQL business state, not built from application ORM visibility.
    with connection.cursor() as cur:
        state={}
        for table,key in (("user","users"),("org","orgs"),("membership","memberships"),("doc","docs"),("doc_share","shares")):
            cur.execute("SELECT * FROM "+table+" ORDER BY id")
            cols=[c[0] for c in cur.description]
            state[key]=[dict(zip(cols,r)) for r in cur.fetchall()]
        return state
