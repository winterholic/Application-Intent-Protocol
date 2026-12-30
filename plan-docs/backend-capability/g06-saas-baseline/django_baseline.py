"""G06 synthetic Django 5.2 ORM reference. No network or real credentials."""
import json
from hashlib import sha256
from django.conf import settings

# Isolated standalone process, never import this into another Django application.
if settings.configured:
    raise RuntimeError("standalone fixture requires unconfigured Django settings")
settings.configure(
    SECRET_KEY="fixture-only-not-a-secret",
    DATABASES={"default":{"ENGINE":"django.db.backends.sqlite3","NAME":":memory:",
                          "OPTIONS":{"transaction_mode":"IMMEDIATE"}}},
    INSTALLED_APPS=[], ROOT_URLCONF=__name__, ALLOWED_HOSTS=["testserver"],
    MIDDLEWARE=[], DEFAULT_AUTO_FIELD="django.db.models.AutoField", DEBUG=False,
)
import django
django.setup()
from django.db import connection, models, transaction
from django.db.models import F, Case, When, Value
from django.http import JsonResponse
from django.urls import path

ADMIN={"OWNER","ADMIN"}
WRITER=ADMIN|{"MEMBER"}
PRINCIPALS={"Bearer fixture:"+name:i for i,name in enumerate(("alice","bob","vera","carol","dave"),1)}

class Org(models.Model):
    name=models.CharField(max_length=100)
    class Meta:
        app_label="g06_fixture"
        db_table="org"

class Member(models.Model):
    org=models.ForeignKey(Org,on_delete=models.PROTECT,db_column="org")
    name=models.CharField(max_length=100)
    email=models.EmailField()
    role=models.CharField(max_length=10)
    class Meta:
        app_label="g06_fixture"
        db_table="member"

class Project(models.Model):
    org=models.ForeignKey(Org,on_delete=models.PROTECT,db_column="org")
    name=models.CharField(max_length=100)
    status=models.CharField(max_length=10)
    owner=models.ForeignKey(Member,on_delete=models.PROTECT,db_column="owner")
    version=models.PositiveIntegerField()
    class Meta:
        app_label="g06_fixture"
        db_table="project"

class Task(models.Model):
    org=models.ForeignKey(Org,on_delete=models.PROTECT,db_column="org")
    project=models.ForeignKey(Project,on_delete=models.PROTECT,db_column="project")
    title=models.CharField(max_length=200)
    description=models.TextField(null=True)
    assignee=models.ForeignKey(Member,null=True,on_delete=models.PROTECT,db_column="assignee",related_name="+")
    creator=models.ForeignKey(Member,on_delete=models.PROTECT,db_column="creator",related_name="+")
    status=models.CharField(max_length=10)
    priority=models.PositiveIntegerField()
    version=models.PositiveIntegerField()
    class Meta:
        app_label="g06_fixture"
        db_table="task"
        constraints=[models.CheckConstraint(condition=models.Q(priority__gte=1,priority__lte=5),name="task_priority_range")]

class Receipt(models.Model):
    actor=models.ForeignKey(Member,on_delete=models.PROTECT,db_column="actor")
    key=models.CharField(max_length=100)
    request_digest=models.CharField(max_length=64)
    result=models.JSONField()
    class Meta:
        app_label="g06_fixture"
        db_table="receipt"
        constraints=[models.UniqueConstraint(fields=["actor","key"],name="receipt_actor_key")]

def make_fixture():
    # Deliberately independent of oracle expectation code.
    with connection.schema_editor() as editor:
        for m in (Org,Member,Project,Task,Receipt): editor.create_model(m)
    Org.objects.bulk_create([Org(id=1,name="Acme"),Org(id=2,name="Globex")])
    Member.objects.bulk_create([Member(id=i,org_id=o,name=n,email=e,role=r)
        for i,o,n,e,r in [(1,1,"Alice","alice@acme.test","OWNER"),(2,1,"Bob","bob@acme.test","MEMBER"),
                          (3,1,"Vera","vera@acme.test","VIEWER"),(4,2,"Carol","carol@globex.test","ADMIN"),
                          (5,2,"Dave","dave@globex.test","MEMBER")]])
    Project.objects.create(id=1,org_id=2,name="Globex roadmap",status="ACTIVE",owner_id=4,version=0)
    Task.objects.create(id=1,org_id=2,project_id=1,title="globex-secret-task",description="confidential",
                        assignee_id=5,creator_id=4,status="TODO",priority=3,version=0)

def close_fixture():
    with connection.schema_editor() as editor:
        for m in (Receipt,Task,Project,Member,Org): editor.delete_model(m)
    connection.close()

class Refusal(Exception):
    def __init__(self,status,code):
        self.status,self.code=status,code

def fail(status,code):
    raise Refusal(status,code)

def principal(request):
    pk=PRINCIPALS.get(request.headers.get("Authorization"))
    actor=Member.objects.filter(pk=pk).first() if pk is not None else None
    if actor is None: fail(401,"UNAUTHENTICATED")
    return actor

def writer(actor):
    if actor.role not in WRITER: fail(403,"FORBIDDEN")

def member_visible(actor,pk):
    return Member.objects.filter(pk=pk,org_id=actor.org_id).exists()

def valid_int(value,minimum=None,maximum=None):
    return type(value) is int and (minimum is None or value>=minimum) and (maximum is None or value<=maximum)

def valid_text(value,maximum=None):
    return isinstance(value,str) and (maximum is None or 1<=len(value)<=maximum)

def payload(request, required, optional):
    try: obj=json.loads(request.body)
    except (ValueError,UnicodeDecodeError): fail(422,"INVALID")
    if type(obj) is not dict or not set(required)<=set(obj) or set(obj)-set(required)-set(optional):
        fail(422,"INVALID")
    for key,value in obj.items():
        if not (required.get(key) or optional[key])(value): fail(422,"INVALID")
    return obj

def nullable(predicate): return lambda x:x is None or predicate(x)
def literal(expected): return lambda x:type(x) is type(expected) and x==expected
def bounded(minimum,maximum): return lambda x:valid_int(x,minimum,maximum)
def text_limit(maximum): return lambda x:valid_text(x,maximum)

def orgs(request,actor):
    if request.method!="GET": fail(405,"METHOD")
    return list(Org.objects.filter(pk=actor.org_id).order_by("id").values("id","name"))

def users(request,actor):
    if request.method!="GET": fail(405,"METHOD")
    qs=Member.objects.filter(org_id=actor.org_id).order_by("id")
    if actor.role in ADMIN: return list(qs.values("id","name","email"))
    return [{"id":r["id"],"name":r["name"],"email":r["visible_email"]}
            for r in qs.annotate(visible_email=Case(When(id=actor.id,then=F("email")),
                        default=Value(None),output_field=models.CharField())).values("id","name","visible_email")]

def projects(request,actor):
    if request.method!="POST": fail(405,"METHOD")
    b=payload(request,{"org":valid_int,"name":text_limit(100),"owner":valid_int,
                      "status":literal("ACTIVE"),"version":literal(0)}, {})
    with transaction.atomic():
        if actor.role not in ADMIN or b["org"]!=actor.org_id or b["owner"]!=actor.id: fail(403,"FORBIDDEN")
        p=Project.objects.create(org_id=b["org"],name=b["name"],owner_id=b["owner"],
                                 status=b["status"],version=b["version"])
        return {"id":p.id}

def tasks(request,actor):
    if request.method=="GET":
        qs=Task.objects.filter(org_id=actor.org_id)
        if "task_id" in request.GET:
            try: qs=qs.filter(pk=int(request.GET["task_id"]))
            except ValueError: fail(422,"INVALID")
        return [{"id":r["id"],"title":r["title"],"description":r["description"],
                 "assignee":r["assignee_id"],"priority":r["priority"],"version":r["version"]}
                for r in qs.order_by("id").values("id","title","description","assignee_id","priority","version")]
    if request.method!="POST": fail(405,"METHOD")
    b=payload(request,{"org":valid_int,"project":valid_int,"title":text_limit(200),
             "creator":valid_int,"status":literal("TODO"),"priority":bounded(1,5),"version":literal(0)},
             {"description":nullable(valid_text),"assignee":nullable(valid_int)})
    with transaction.atomic():
        writer(actor)
        if b["org"]!=actor.org_id or b["creator"]!=actor.id: fail(403,"FORBIDDEN")
        if not Project.objects.filter(pk=b["project"],org_id=actor.org_id).exists(): fail(404,"MISSING_TARGET")
        if b.get("assignee") is not None and not member_visible(actor,b["assignee"]): fail(404,"MISSING_TARGET")
        t=Task.objects.create(org_id=b["org"],project_id=b["project"],title=b["title"],description=b.get("description"),
                  assignee_id=b.get("assignee"),creator_id=b["creator"],status=b["status"],priority=b["priority"],version=b["version"])
        return {"id":t.id}

def edit(request,actor,task_id):
    if request.method!="PATCH": fail(405,"METHOD")
    patch=payload(request,{"version":bounded(0,1000000)},
                  {"title":text_limit(200),"description":nullable(valid_text),"assignee":nullable(valid_int),
                   "priority":bounded(1,5)})
    version=patch.pop("version")
    key=request.headers.get("Idempotency-Key")
    if not patch or (key is not None and not 1<=len(key)<=100): fail(422,"INVALID")
    digest=sha256(json.dumps([task_id,version,patch],sort_keys=True,separators=(",",":")).encode()).hexdigest()
    with transaction.atomic():
        scoped=Task.objects.filter(pk=task_id,org_id=actor.org_id)
        row=scoped.first()
        if row is None: fail(404,"MISSING_TARGET")
        writer(actor)
        if actor.id not in (row.creator_id,row.assignee_id) and actor.role not in ADMIN: fail(403,"FORBIDDEN")
        if patch.get("assignee") is not None and not member_visible(actor,patch["assignee"]): fail(404,"MISSING_TARGET")
        if key:
            receipt=Receipt.objects.filter(actor_id=actor.id,key=key).first()
            if receipt:
                if receipt.request_digest!=digest: fail(409,"KEY_CONFLICT")
                return {**receipt.result,"replayed":True}
        if row.status=="DONE": fail(409,"STATE")
        if row.version!=version: fail(409,"CONFLICT")
        if "assignee" in patch: patch["assignee_id"]=patch.pop("assignee")
        if scoped.filter(version=version).update(**patch,version=F("version")+1)!=1: fail(409,"CONFLICT")
        result={"id":task_id,"version":version+1,"replayed":False}
        if key: Receipt.objects.create(actor_id=actor.id,key=key,request_digest=digest,result=result)
        return result

def view(handler):
    def endpoint(request,**params):
        try: return JsonResponse(handler(request,principal(request),**params),safe=False)
        except Refusal as failure: return JsonResponse({"detail":{"code":failure.code}},status=failure.status)
    return endpoint

urlpatterns=[path("orgs",view(orgs)),path("users",view(users)),path("projects",view(projects)),
             path("tasks",view(tasks)),path("tasks/<int:task_id>",view(edit))]

def oracle():
    # Read raw SQL through DB driver, independently of ORM query/policy implementation.
    with connection.cursor() as cur:
        result={}
        for table,key in (("org","orgs"),("member","users"),("project","projects"),("task","tasks")):
            cur.execute("SELECT * FROM "+table+" ORDER BY id")
            columns=[c[0] for c in cur.description]
            result[key]=[dict(zip(columns,row)) for row in cur.fetchall()]
        cur.execute("SELECT count(*) FROM receipt")
        result["receipts"]=cur.fetchone()[0]
        return result
