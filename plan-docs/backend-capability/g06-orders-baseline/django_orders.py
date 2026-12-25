"""Independent Django ORM Orders target-A normalized synthetic reference."""
import json,hashlib,os
from django.conf import settings
if settings.configured:raise RuntimeError("standalone fixture requires unconfigured Django settings")
settings.configure(SECRET_KEY="fixture-only-not-a-secret",DATABASES={"default":{"ENGINE":"django.db.backends.sqlite3","NAME":os.environ.get("G06_DJANGO_DB",":memory:"),"OPTIONS":{"transaction_mode":"IMMEDIATE","timeout":10}}},INSTALLED_APPS=[],ROOT_URLCONF=__name__,ALLOWED_HOSTS=["testserver"],MIDDLEWARE=[],DEBUG=False,DEFAULT_AUTO_FIELD="django.db.models.AutoField")
import django
django.setup()
from django.db import connection,models,transaction
from django.db.models import F,Q
from django.http import JsonResponse
from django.urls import path
PRINCIPALS={"Bearer fixture:olga":1,"Bearer fixture:pavel":2}
class Member(models.Model):
    name=models.CharField(max_length=50)
    class Meta:
        app_label="g06_orders"
        db_table="member"
class Product(models.Model):
    sku=models.CharField(max_length=40,unique=True)
    stock=models.PositiveIntegerField()
    price=models.PositiveIntegerField()
    class Meta:
        app_label="g06_orders"
        db_table="product"
class Order(models.Model):
    owner=models.ForeignKey(Member,on_delete=models.PROTECT,db_column="owner")
    total=models.PositiveIntegerField()
    placed=models.PositiveIntegerField(default=1)
    class Meta:
        app_label="g06_orders"
        db_table="order"
        constraints=[models.CheckConstraint(condition=Q(placed=1),name="order_placed")]
class OrderLine(models.Model):
    order=models.ForeignKey(Order,on_delete=models.PROTECT,db_column="order")
    product=models.ForeignKey(Product,on_delete=models.PROTECT,db_column="product")
    qty=models.PositiveIntegerField()
    unitPrice=models.PositiveIntegerField()
    class Meta:
        app_label="g06_orders"
        db_table="order_line"
        constraints=[models.CheckConstraint(condition=Q(qty__gte=1,qty__lte=1000),name="line_qty")]
class Receipt(models.Model):
    actor=models.ForeignKey(Member,on_delete=models.PROTECT,db_column="actor")
    key=models.CharField(max_length=100)
    request_digest=models.CharField(max_length=64)
    result=models.TextField()
    class Meta:
        app_label="g06_orders"
        db_table="receipt"
        constraints=[models.UniqueConstraint(fields=["actor","key"],name="receipt_actor_key")]
def make_fixture():
    with connection.schema_editor() as e:
        for m in (Member,Product,Order,OrderLine,Receipt):e.create_model(m)
    Member.objects.bulk_create([Member(id=1,name="Olga"),Member(id=2,name="Pavel")])
    Product.objects.bulk_create([Product(id=i,sku=s,stock=n,price=p) for i,s,n,p in [(1,"A",10,200),(2,"B",5,50),(3,"C",5,10),(4,"D",3,10),(5,"E",4,10),(6,"F",4,10),(7,"G",4,10)]])
def close_fixture():
    with connection.schema_editor() as e:
        for m in (Receipt,OrderLine,Order,Product,Member):e.delete_model(m)
    connection.close()
class Refusal(Exception):
    def __init__(self,status,code):self.status,self.code=status,code
def fail(s,c):raise Refusal(s,c)
def actor(request):
    a=PRINCIPALS.get(request.headers.get("Authorization"))
    if a is None:fail(401,"UNAUTHENTICATED")
    return a
def method(request,wanted):
    if request.method!=wanted:fail(405,"METHOD")
def integer(x):return type(x) is int
def range_(lo,hi):return lambda x:integer(x) and lo<=x<=hi
def exact(v):return lambda x:type(x) is type(v) and x==v
def valid(obj,required):
    if type(obj) is not dict or set(obj)!=set(required):fail(422,"INVALID")
    for k,fn in required.items():
        if not fn(obj[k]):fail(422,"INVALID")
    return True
def parse_bundle(request):
    try:b=json.loads(request.body)
    except (ValueError,UnicodeDecodeError):fail(422,"INVALID")
    valid(b,{"atomic":lambda x:type(x) is list and 1<=len(x)<=20})
    for op in b["atomic"]:
        if type(op) is not dict:fail(422,"INVALID")
        if op.get("create")=="Order":
            valid(op,{"create":exact("Order"),"values":lambda x:valid(x,{"owner":integer,"total":range_(0,1000000000),"placed":exact(True)})})
        elif op.get("create")=="OrderLine":
            valid(op,{"create":exact("OrderLine"),"values":lambda x:valid(x,{"product":integer,"qty":range_(1,1000),"unitPrice":range_(0,1000000)}),
                      "refs":lambda x:valid(x,{"order":lambda t:valid(t,{"created":range_(0,1000000)})})})
        elif op.get("apply")=="Product.take":
            valid(op,{"apply":exact("Product.take"),"target":lambda x:valid(x,{"ids":lambda v:type(v) is list and len(v)==1 and integer(v[0])}),
                      "input":lambda x:valid(x,{"qty":range_(1,1000)})})
        else:fail(422,"INVALID")
    return b
def bundle(request,a):
    method(request,"POST")
    key=request.headers.get("Idempotency-Key")
    if key is None or not 1<=len(key)<=100:fail(422,"INVALID")
    b=parse_bundle(request)
    dg=hashlib.sha256(json.dumps(b,sort_keys=True,separators=(",",":")).encode()).hexdigest()
    with transaction.atomic():
        receipt=Receipt.objects.filter(actor_id=a,key=key).first()
        if receipt is not None:
            if receipt.request_digest!=dg:fail(409,"KEY_CONFLICT")
            return {**json.loads(receipt.result),"replayed":True}
        created=[]
        for op in b["atomic"]:
            if op.get("create")=="Order":
                v=op["values"]
                if v["owner"]!=a:fail(403,"FORBIDDEN")
                # Source target-A intentionally accepts caller total, no server sum claim.
                o=Order.objects.create(owner_id=a,total=v["total"],placed=1)
                created.append({"resource":"Order","id":o.id})
            elif op.get("create")=="OrderLine":
                v=op["values"];ref=op["refs"]["order"]["created"]
                if ref>=len(created) or created[ref]["resource"]!="Order":fail(422,"INVALID")
                oid=created[ref]["id"]
                if not Order.objects.filter(pk=oid,owner_id=a).exists():fail(403,"FORBIDDEN")
                p=Product.objects.filter(pk=v["product"]).first()
                if p is None:fail(404,"MISSING_TARGET")
                if p.price!=v["unitPrice"]:fail(403,"FORBIDDEN")
                l=OrderLine.objects.create(order_id=oid,product_id=p.id,qty=v["qty"],unitPrice=v["unitPrice"])
                created.append({"resource":"OrderLine","id":l.id})
            else:
                id=op["target"]["ids"][0];qty=op["input"]["qty"]
                scoped=Product.objects.filter(pk=id)
                if not scoped.exists():fail(404,"MISSING_TARGET")
                if scoped.filter(stock__gte=qty).update(stock=F("stock")-qty)!=1:fail(409,"INVALID_STATE")
        result={"created":created,"replayed":False}
        Receipt.objects.create(actor_id=a,key=key,request_digest=dg,result=json.dumps(result,sort_keys=True))
        return result
def products(request,a):
    method(request,"GET")
    return list(Product.objects.order_by("id").values("id","sku","stock","price"))
def orders(request,a):
    method(request,"GET")
    return list(Order.objects.filter(owner_id=a).order_by("id").values("id","total","placed"))
def lines(request,a):
    method(request,"GET")
    try:id=int(request.GET["order"])
    except (KeyError,ValueError):fail(422,"INVALID")
    return [{"id":r["id"],"product":r["product_id"],"qty":r["qty"],"unitPrice":r["unitPrice"]} for r in OrderLine.objects.filter(order_id=id,order__owner_id=a).order_by("id").values("id","product_id","qty","unitPrice")]
def wrap(handler):
    def endpoint(request,**kwargs):
        try:return JsonResponse(handler(request,actor(request),**kwargs),safe=False)
        except Refusal as e:return JsonResponse({"detail":{"code":e.code}},status=e.status)
    return endpoint
urlpatterns=[path("bundle",wrap(bundle)),path("products",wrap(products)),path("orders",wrap(orders)),path("lines",wrap(lines))]
def oracle():
    with connection.cursor() as cur:
        state={}
        for table,key in (("member","members"),("product","products"),('"order"',"orders"),("order_line","lines")):
            cur.execute("SELECT * FROM "+table+" ORDER BY id")
            cols=[c[0] for c in cur.description]
            state[key]=[dict(zip(cols,r)) for r in cur.fetchall()]
        cur.execute("SELECT actor,key,request_digest,result FROM receipt ORDER BY id")
        state["receipts"]=[dict(zip(("actor","key","request_digest","result"),r)) for r in cur.fetchall()]
        return state
