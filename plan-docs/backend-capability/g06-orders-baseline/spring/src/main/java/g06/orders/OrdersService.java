package g06.orders;
import jakarta.persistence.*;
import java.util.*;
import java.util.function.Predicate;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import org.springframework.stereotype.Service;
import org.springframework.transaction.annotation.Transactional;
import tools.jackson.databind.ObjectMapper;
@Service @Transactional
public class OrdersService {
 @PersistenceContext EntityManager em;
 private static final Map<String,Integer> PRINCIPALS=Map.of("Bearer fixture:olga",1,"Bearer fixture:pavel",2);
 static class Refusal extends RuntimeException{private static final long serialVersionUID=1L;final int status;final String code;Refusal(int s,String c){status=s;code=c;}}
 static void fail(int s,String c){throw new Refusal(s,c);}
 static Map<String,Object> map(Object...kv){Map<String,Object> m=new LinkedHashMap<>();for(int i=0;i<kv.length;i+=2)m.put((String)kv[i],kv[i+1]);return m;}
 int actor(String auth){Integer a=auth==null?null:PRINCIPALS.get(auth);if(a==null||em.find(Member.class,a)==null)fail(401,"UNAUTHENTICATED");return a;}
 static boolean integer(Object x){return x instanceof Integer;}
 static Predicate<Object> range(int lo,int hi){return x->integer(x)&&(Integer)x>=lo&&(Integer)x<=hi;}
 static Predicate<Object> literal(Object v){return v::equals;}
 static Map<?,?> valid(Object x,Map<String,Predicate<Object>> fields){
  if(!(x instanceof Map<?,?>))fail(422,"INVALID");
  Map<?,?> m=(Map<?,?>)x;
  if(!m.keySet().equals(fields.keySet()))fail(422,"INVALID");
  for(var e:fields.entrySet())if(!e.getValue().test(m.get(e.getKey())))fail(422,"INVALID");
  return m;
 }
 static boolean shape(Object x,Map<String,Predicate<Object>> fields){valid(x,fields);return true;}
 static List<?> parse(Map<String,Object>b){
  valid(b,Map.of("atomic",x->x instanceof List<?> xs&&xs.size()>=1&&xs.size()<=20));
  var ops=(List<?>)b.get("atomic");
  for(Object raw:ops){
   if(!(raw instanceof Map<?,?>))fail(422,"INVALID");
   var op=(Map<?,?>)raw;
   if("Order".equals(op.get("create")))valid(op,Map.of("create",literal("Order"),"values",x->shape(x,Map.of("owner",OrdersService::integer,"total",range(0,1000000000),"placed",literal(true)))));
   else if("OrderLine".equals(op.get("create")))valid(op,Map.of("create",literal("OrderLine"),"values",x->shape(x,Map.of("product",OrdersService::integer,"qty",range(1,1000),"unitPrice",range(0,1000000))),"refs",x->shape(x,Map.of("order",y->shape(y,Map.of("created",range(0,1000000)))))));
   else if("Product.take".equals(op.get("apply")))valid(op,Map.of("apply",literal("Product.take"),"target",x->shape(x,Map.of("ids",y->y instanceof List<?> ys&&ys.size()==1&&integer(ys.getFirst()))),"input",x->shape(x,Map.of("qty",range(1,1000)))));
   else fail(422,"INVALID");
  }
  return ops;
 }
 static String stable(Object x,boolean pretty){
  String sep=pretty?", ":",",colon=pretty?": ":":";
  if(x instanceof List<?> list)return "["+String.join(sep,list.stream().map(v->stable(v,pretty)).toList())+"]";
  if(x instanceof Map<?,?> m){
   var keys=m.keySet().stream().map(String.class::cast).sorted().toList();
   return "{"+String.join(sep,keys.stream().map(k->stable(k,pretty)+colon+stable(m.get(k),pretty)).toList())+"}";
  }
  return new ObjectMapper().writeValueAsString(x);
 }
 public List<Map<String,Object>> products(String auth){
  actor(auth);return em.createQuery("select p from OrdProduct p order by p.id",Product.class).getResultList().stream().map(p->map("id",p.id,"sku",p.sku,"stock",p.stock,"price",p.price)).toList();
 }
 public List<Map<String,Object>> orders(String auth){
  int a=actor(auth);return em.createQuery("select o from OrdOrder o where o.owner=:actor order by o.id",Order.class).setParameter("actor",a).getResultList().stream().map(o->map("id",o.id,"total",o.total,"placed",o.placed)).toList();
 }
 public List<Map<String,Object>> lines(String auth,Integer id){
  int a=actor(auth);if(id==null)fail(422,"INVALID");
  return em.createQuery("select l from OrdLine l where l.orderId=:id and exists(select o.id from OrdOrder o where o.id=l.orderId and o.owner=:actor) order by l.id",Line.class).setParameter("id",id).setParameter("actor",a).getResultList().stream().map(l->map("id",l.id,"product",l.product,"qty",l.qty,"unitPrice",l.unitPrice)).toList();
 }
 public Map<String,Object> bundle(String auth,String key,Map<String,Object>b){
  int a=actor(auth);
  if(key==null||key.isEmpty()||key.length()>100)fail(422,"INVALID");
  var ops=parse(b);
  String digest;
  try{digest=HexFormat.of().formatHex(MessageDigest.getInstance("SHA-256").digest(stable(b,false).getBytes(StandardCharsets.UTF_8)));}catch(Exception e){throw new IllegalStateException(e);}
  // Transactional synthetic ID allocator matches normalized rollback IDs, unlike generated PG/H2 sequences.
  // A single PESSIMISTIC_WRITE allocator row serializes these bundle writes; no fine-grained PG lock claim.
  Allocator alloc=em.find(Allocator.class,1,LockModeType.PESSIMISTIC_WRITE);
  var old=em.createQuery("select r from OrdReceipt r where r.actor=:actor and r.key=:key",Receipt.class).setParameter("actor",a).setParameter("key",key).getResultList();
  if(!old.isEmpty()){
   Receipt r=old.getFirst();if(!r.digest.equals(digest))fail(409,"KEY_CONFLICT");
   @SuppressWarnings("unchecked") Map<String,Object> result=new ObjectMapper().readValue(r.result,Map.class);
   result.put("replayed",true);return result;
  }
  List<Map<String,Object>> created=new ArrayList<>();
  for(Object raw:ops){
   var op=(Map<?,?>)raw;
   if("Order".equals(op.get("create"))){
    var v=(Map<?,?>)op.get("values");if((Integer)v.get("owner")!=a)fail(403,"FORBIDDEN");
    // Deliberate target-A source limitation: caller asserts total; no server total recompute.
    Order o=new Order();o.id=alloc.nextOrder++;o.owner=a;o.total=(Integer)v.get("total");o.placed=1;em.persist(o);em.flush();
    created.add(map("resource","Order","id",o.id));
   }else if("OrderLine".equals(op.get("create"))){
    var v=(Map<?,?>)op.get("values");int ref=(Integer)((Map<?,?>)((Map<?,?>)op.get("refs")).get("order")).get("created");
    if(ref>=created.size()||!"Order".equals(created.get(ref).get("resource")))fail(422,"INVALID");
    int oid=(Integer)created.get(ref).get("id");
    Order o=em.find(Order.class,oid);if(o==null||o.owner!=a)fail(403,"FORBIDDEN");
    Product p=em.find(Product.class,(Integer)v.get("product"));if(p==null)fail(404,"MISSING_TARGET");
    if(!p.price.equals(v.get("unitPrice")))fail(403,"FORBIDDEN");
    Line l=new Line();l.id=alloc.nextLine++;l.orderId=oid;l.product=p.id;l.qty=(Integer)v.get("qty");l.unitPrice=(Integer)v.get("unitPrice");em.persist(l);em.flush();
    created.add(map("resource","OrderLine","id",l.id));
   }else{
    int id=(Integer)((List<?>)((Map<?,?>)op.get("target")).get("ids")).getFirst();
    int qty=(Integer)((Map<?,?>)op.get("input")).get("qty");
    if(em.find(Product.class,id)==null)fail(404,"MISSING_TARGET");
    if(em.createQuery("update OrdProduct p set p.stock=p.stock-:qty where p.id=:id and p.stock>=:qty").setParameter("qty",qty).setParameter("id",id).executeUpdate()!=1)fail(409,"INVALID_STATE");
   }
  }
  Map<String,Object> result=map("created",created,"replayed",false);
  Receipt r=new Receipt();r.actor=a;r.key=key;r.digest=digest;r.result=stable(result,true);em.persist(r);em.flush();
  return result;
 }
}
