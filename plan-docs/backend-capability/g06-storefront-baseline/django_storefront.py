"""Django ORM synthetic storefront payment-double, no real payment or provider."""
import os,json,hashlib
from django.conf import settings
if settings.configured:raise RuntimeError("standalone fixture requires unconfigured Django settings")
settings.configure(SECRET_KEY="fixture-only-not-a-secret",DATABASES={"default":{"ENGINE":"django.db.backends.sqlite3","NAME":os.environ.get("G06_DJANGO_DB",":memory:"),"OPTIONS":{"transaction_mode":"IMMEDIATE","timeout":10}}},INSTALLED_APPS=[],ROOT_URLCONF=__name__,ALLOWED_HOSTS=["testserver"],MIDDLEWARE=[],DEBUG=False,DEFAULT_AUTO_FIELD="django.db.models.AutoField")
import django
django.setup()
from django.db import connection,models,transaction
from django.db.models import F,Q,Sum
from django.http import JsonResponse
from django.urls import path
PRINCIPALS={"Bearer fixture:"+n:i for i,n in enumerate(("olga","pavel","sam","gate"),1)}
class Member(models.Model):
    name=models.CharField(max_length=50);role=models.CharField(max_length=10)
    class Meta:
        app_label="g06_storefront"
        db_table="member"
class Product(models.Model):
    sku=models.CharField(max_length=40);stock=models.PositiveIntegerField();price=models.PositiveIntegerField();cost=models.PositiveIntegerField()
    class Meta:
        app_label="g06_storefront"
        db_table="product"
class Order(models.Model):
    owner=models.ForeignKey(Member,on_delete=models.PROTECT,db_column="owner")
    total=models.PositiveIntegerField();paid=models.PositiveIntegerField();state=models.CharField(max_length=10);reserved=models.PositiveIntegerField()
    class Meta:
        app_label="g06_storefront"
        db_table="order"
        constraints=[models.CheckConstraint(condition=Q(state__in=["PLACED","PAID","SHIPPED","CANCELLED"]),name="sf_state"),models.CheckConstraint(condition=Q(reserved__in=[0,1]),name="sf_reserved")]
class Line(models.Model):
    order=models.ForeignKey(Order,on_delete=models.PROTECT,db_column="order")
    product=models.ForeignKey(Product,on_delete=models.PROTECT,db_column="product")
    qty=models.PositiveIntegerField();unitPrice=models.PositiveIntegerField()
    class Meta:
        app_label="g06_storefront"
        db_table="order_line"
        constraints=[models.CheckConstraint(condition=Q(qty__gte=1,qty__lte=1000),name="sf_line_qty")]
class Payment(models.Model):
    order=models.ForeignKey(Order,on_delete=models.PROTECT,db_column="order")
    amount=models.PositiveIntegerField();providerRef=models.CharField(max_length=60,unique=True)
    class Meta:
        app_label="g06_storefront"
        db_table="payment"
        constraints=[models.CheckConstraint(condition=Q(amount__gt=0),name="sf_amount")]
class Receipt(models.Model):
    actor=models.ForeignKey(Member,on_delete=models.PROTECT,db_column="actor")
    key=models.CharField(max_length=100);request_digest=models.CharField(max_length=64);result=models.JSONField()
    class Meta:
        app_label="g06_storefront"
        db_table="receipt"
        constraints=[models.UniqueConstraint(fields=["actor","key"],name="sf_actor_key")]

def make_fixture():
    with connection.schema_editor() as e:
        for m in (Member,Product,Order,Line,Payment,Receipt):e.create_model(m)
    Member.objects.bulk_create([Member(id=i,name=n,role=r) for i,n,r in [(1,"Olga","CUSTOMER"),(2,"Pavel","CUSTOMER"),(3,"Sam","STAFF"),(4,"Gate","GATEWAY")]])
    Product.objects.bulk_create([Product(id=i,sku=s,stock=n,price=p,cost=c) for i,s,n,p,c in [(1,"A",10,200,120),(2,"B",5,50,30),(3,"C",4,10,6),(4,"D",4,10,6),(5,"E",6,100,60),(6,"F",6,100,60),(7,"G",2,0,0)]])
def close_fixture():
    with connection.schema_editor() as e:
        for m in (Receipt,Payment,Line,Order,Product,Member):e.delete_model(m)
    connection.close()
class Refusal(Exception):
    def __init__(self,s,c):self.status,self.code=s,c
def fail(s,c):raise Refusal(s,c)
def actor(request):
    id=PRINCIPALS.get(request.headers.get("Authorization"))
    a=Member.objects.filter(pk=id).first() if id is not None else None
    if a is None:fail(401,"UNAUTHENTICATED")
    return a
def method(request,wanted):
    if request.method!=wanted:fail(405,"METHOD")
def integer(x):return type(x) is int
def range_(lo,hi):return lambda x:integer(x) and lo<=x<=hi
def text(maxlen):return lambda x:isinstance(x,str) and 1<=len(x)<=maxlen
def nullable(fn):return lambda x:x is None or fn(x)
def choose(*v):return lambda x:x in v
def payload(request,required,optional=None):
    try:b=json.loads(request.body)
    except (ValueError,UnicodeDecodeError):fail(422,"INVALID")
    optional=optional or {}
    if type(b) is not dict or not set(required)<=set(b) or set(b)-set(required)-set(optional):fail(422,"INVALID")
    for k,v in b.items():
        if not (required[k] if k in required else optional[k])(v):fail(422,"INVALID")
    return b
def param_int(request,key,default=None):
    if key not in request.GET:return default
    try:return int(request.GET[key])
    except ValueError:fail(422,"INVALID")
def idempotent(request,a,path,b,fn):
    key=request.headers.get("Idempotency-Key")
    if key is None or not 1<=len(key)<=100:fail(422,"INVALID")
    dg=hashlib.sha256(json.dumps([path,b],sort_keys=True,separators=(",",":")).encode()).hexdigest()
    with transaction.atomic():
        old=Receipt.objects.filter(actor_id=a.id,key=key).first()
        if old:
            if old.request_digest!=dg:fail(409,"KEY_CONFLICT")
            return {**old.result,"replayed":True}
        result=fn()
        Receipt.objects.create(actor_id=a.id,key=key,request_digest=dg,result=result)
        return {**result,"replayed":False}
def visible(d,a):return d is not None and (d.owner_id==a.id or a.role in ("STAFF","GATEWAY"))
def target(id,a):
    d=Order.objects.filter(pk=id).first()
    if not visible(d,a):fail(404,"MISSING_TARGET")
    return d
def checkout(request,a):
    method(request,"POST")
    b=payload(request,{"owner":integer,"product1":integer,"qty1":range_(1,1000)},{"product2":nullable(integer),"qty2":nullable(range_(1,1000)),"product3":nullable(integer),"qty3":nullable(range_(1,1000))})
    b={**{"product2":None,"qty2":None,"product3":None,"qty3":None},**b}
    def apply():
        if b["owner"]!=a.id:fail(403,"FORBIDDEN")
        slots=[(b[f"product{i}"],b[f"qty{i}"]) for i in range(1,4)]
        if any((p is None)!=(q is None) for p,q in slots) or (b["product2"] is None and b["product3"] is not None):fail(422,"BAD_ITEMS")
        items=sorted((p,q) for p,q in slots if p is not None)
        if len({p for p,q in items})!=len(items):fail(422,"DUPLICATE_PRODUCT")
        details=[];total=0
        for p,q in items:
            qs=Product.objects.filter(pk=p);row=qs.first()
            if row is None:fail(404,"NO_SUCH_PRODUCT")
            if qs.filter(stock__gte=q).update(stock=F("stock")-q)!=1:fail(409,"INSUFFICIENT_STOCK")
            total+=q*row.price;details.append((p,q,row.price))
        if total>1000000000:fail(422,"INVALID")
        d=Order.objects.create(owner_id=a.id,total=0,paid=0,state="PLACED",reserved=0)
        for p,q,price in details:Line.objects.create(order_id=d.id,product_id=p,qty=q,unitPrice=price)
        if Order.objects.filter(pk=d.id,state="PLACED",reserved=0,total=0).update(total=total,reserved=1)!=1:fail(409,"INVALID_STATE")
        return {"id":d.id,"total":total,"lines":len(details)}
    return idempotent(request,a,"/checkout",b,apply)
def probe(request,a):
    method(request,"POST")
    return {"payload":payload(request,{"payload":lambda x:True})["payload"]}
def pay_transition(id,amount,a):
    if a.role!="GATEWAY":fail(403,"FORBIDDEN")
    target(id,a)
    if Order.objects.filter(pk=id,state="PLACED",reserved=1,total=amount).update(state="PAID",paid=F("paid")+amount)!=1:fail(409,"INVALID_STATE")
def payment(request,a):
    method(request,"POST")
    amount=range_(1,1000000000)
    b=payload(request,{"order":integer,"ledgerAmount":amount,"payAmount":amount,"providerRef":text(60)})
    def apply():
        if a.role!="GATEWAY":fail(403,"FORBIDDEN")
        d=target(b["order"],a)
        if b["ledgerAmount"]!=d.total:fail(403,"FORBIDDEN")
        if Payment.objects.filter(providerRef=b["providerRef"]).exists():fail(409,"ALREADY_EXISTS")
        Payment.objects.create(order_id=d.id,amount=b["ledgerAmount"],providerRef=b["providerRef"])
        pay_transition(d.id,b["payAmount"],a)
        return {"id":d.id}
    return idempotent(request,a,"/payment-callback",b,apply)
def direct_pay(request,a,id):
    method(request,"POST");b=payload(request,{"amount":range_(1,1000000000)})
    def apply():pay_transition(id,b["amount"],a);return {"id":id}
    return idempotent(request,a,f"/orders/{id}/pay",b,apply)
def ship(request,a,id):
    method(request,"POST");b=payload(request,{})
    def apply():
        if a.role!="STAFF":fail(403,"FORBIDDEN")
        target(id,a)
        if Order.objects.filter(pk=id,state="PAID").update(state="SHIPPED")!=1:fail(409,"INVALID_STATE")
        return {"id":id}
    return idempotent(request,a,f"/orders/{id}/ship",b,apply)
def cancel(request,a,id):
    method(request,"POST");b=payload(request,{})
    def apply():
        d=target(id,a)
        if d.owner_id!=a.id and a.role!="STAFF":fail(403,"FORBIDDEN")
        if Order.objects.filter(pk=id,reserved=1,state__in=["PLACED","PAID"]).update(state="CANCELLED")!=1:fail(409,"INVALID_STATE")
        restored=0
        for r in Line.objects.filter(order_id=id).values("product_id").annotate(n=Sum("qty")).order_by("product_id"):
            Product.objects.filter(pk=r["product_id"]).update(stock=F("stock")+r["n"]);restored+=r["n"]
        # No refund: canonical paid cancellation retains paid and ledger.
        return {"id":id,"restored":restored}
    return idempotent(request,a,f"/orders/{id}/cancel",b,apply)
def orders(request,a):
    if request.method=="GET":
        id=param_int(request,"id");qs=Order.objects.order_by("id")
        if id is not None:qs=qs.filter(pk=id)
        return [{"id":d.id,"owner":d.owner_id,"total":d.total,"paid":d.paid,"state":d.state,"reserved":d.reserved} for d in qs if visible(d,a)]
    method(request,"POST")
    b=payload(request,{"owner":integer,"total":integer,"paid":integer,"state":choose("PLACED","PAID","SHIPPED","CANCELLED"),"reserved":lambda x:type(x)is bool})
    def apply():
        if b["owner"]!=a.id:fail(404,"MISSING_TARGET")
        if b["total"]!=0 or b["paid"]!=0 or b["state"]!="PLACED" or b["reserved"]:fail(403,"FORBIDDEN")
        d=Order.objects.create(owner_id=a.id,total=0,paid=0,state="PLACED",reserved=0)
        return {"id":d.id}
    return idempotent(request,a,"/orders",b,apply)
def lines(request,a):
    if request.method=="GET":
        id=param_int(request,"order");d=Order.objects.filter(pk=id).first()
        if d is None or (d.owner_id!=a.id and a.role!="STAFF"):return []
        return [{"id":r.id,"order":r.order_id,"product":r.product_id,"qty":r.qty,"unitPrice":r.unitPrice} for r in Line.objects.filter(order_id=id).order_by("id")]
    method(request,"POST")
    b=payload(request,{"order":integer,"product":integer,"qty":range_(1,1000),"unitPrice":range_(0,1000000)})
    def apply():
        d=target(b["order"],a);p=Product.objects.filter(pk=b["product"]).first()
        if p is None:fail(404,"MISSING_TARGET")
        if d.owner_id!=a.id or d.state!="PLACED" or d.reserved or d.total or p.price!=b["unitPrice"]:fail(403,"FORBIDDEN")
        l=Line.objects.create(order_id=d.id,product_id=p.id,qty=b["qty"],unitPrice=b["unitPrice"])
        return {"id":l.id}
    return idempotent(request,a,"/lines",b,apply)
def products(request,a):
    method(request,"GET");id=param_int(request,"id");qs=Product.objects.order_by("id")
    if id is not None:qs=qs.filter(pk=id)
    return [{"id":p.id,"sku":p.sku,"stock":p.stock,"price":p.price,"cost":p.cost if a.role=="STAFF" else None} for p in qs]
def receive(request,a,id):
    method(request,"POST");b=payload(request,{"qty":range_(1,100000)})
    def apply():
        if a.role!="STAFF":fail(403,"FORBIDDEN")
        if Product.objects.filter(pk=id).update(stock=F("stock")+b["qty"])!=1:fail(404,"MISSING_TARGET")
        return {"id":id}
    return idempotent(request,a,f"/products/{id}/receive",b,apply)
def internal(request,a,action):fail(404,"NOT_EXPOSED")
def receipt(request,a,key):
    method(request,"GET")
    r=Receipt.objects.filter(actor_id=a.id,key=key).first()
    if r is None:fail(404,"MISSING_TARGET")
    return {"committed":True,"result":r.result}
def wrap(handler):
    def endpoint(request,**kw):
        try:return JsonResponse(handler(request,actor(request),**kw),safe=False)
        except Refusal as e:return JsonResponse({"detail":{"code":e.code}},status=e.status)
    return endpoint
urlpatterns=[path("checkout",wrap(checkout)),path("probe-json",wrap(probe)),path("payment-callback",wrap(payment)),path("orders",wrap(orders)),path("orders/<int:id>/pay",wrap(direct_pay)),path("orders/<int:id>/ship",wrap(ship)),path("orders/<int:id>/cancel",wrap(cancel)),path("lines",wrap(lines)),path("products",wrap(products)),path("products/<int:id>/receive",wrap(receive)),path("internal/<str:action>",wrap(internal)),path("fixture-receipts/<str:key>",wrap(receipt))]
def oracle():
    with connection.cursor() as cur:
        state={}
        for table,key in (("member","members"),("product","products"),('"order"',"orders"),("order_line","lines"),("payment","payments")):
            cur.execute("SELECT * FROM "+table+" ORDER BY id");cols=[c[0] for c in cur.description]
            state[key]=[dict(zip(cols,r)) for r in cur.fetchall()]
        cur.execute("SELECT actor,key,request_digest,result FROM receipt ORDER BY id")
        state["receipts"]=[dict(actor=a,key=k,request_digest=d,result=json.loads(r)) for a,k,d,r in cur.fetchall()]
        return state
