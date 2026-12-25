package g06.storefront;
import jakarta.persistence.*;
import java.util.*;
import java.util.function.*;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import org.springframework.stereotype.Service;
import org.springframework.transaction.annotation.Transactional;
import tools.jackson.databind.ObjectMapper;
@Service @Transactional
public class StorefrontService {
 @PersistenceContext EntityManager em;
 private static final Map<String,Integer> PRINCIPALS=Map.of("Bearer fixture:olga",1,"Bearer fixture:pavel",2,"Bearer fixture:sam",3,"Bearer fixture:gate",4);
 static class Refusal extends RuntimeException{private static final long serialVersionUID=1L;final int status;final String code;Refusal(int s,String c){status=s;code=c;}}
 static void fail(int s,String c){throw new Refusal(s,c);}
 static Map<String,Object> map(Object...kv){Map<String,Object> m=new LinkedHashMap<>();for(int i=0;i<kv.length;i+=2)m.put((String)kv[i],kv[i+1]);return m;}
 Member actor(String auth){Integer id=auth==null?null:PRINCIPALS.get(auth);Member a=id==null?null:em.find(Member.class,id);if(a==null)fail(401,"UNAUTHENTICATED");return a;}
 static boolean integer(Object x){return x instanceof Integer;}
 static Predicate<Object> range(int lo,int hi){return x->integer(x)&&(Integer)x>=lo&&(Integer)x<=hi;}
 static Predicate<Object> text(int max){return x->x instanceof String s&&!s.isEmpty()&&s.length()<=max;}
 static Predicate<Object> nullable(Predicate<Object> p){return x->x==null||p.test(x);}
 static Predicate<Object> choice(Object...values){return x->Arrays.asList(values).contains(x);}
 static void validate(Map<String,Object>b,Map<String,Predicate<Object>> required,Map<String,Predicate<Object>> optional){
  if(b==null||!b.keySet().containsAll(required.keySet()))fail(422,"INVALID");
  for(var e:b.entrySet()){var fn=required.getOrDefault(e.getKey(),optional.get(e.getKey()));if(fn==null||!fn.test(e.getValue()))fail(422,"INVALID");}
 }
 static Integer i(Map<String,Object>b,String k){return (Integer)b.get(k);}
 static String str(Map<String,Object>b,String k){return (String)b.get(k);}
 static String stable(Object x){
  if(x instanceof List<?> list)return "["+String.join(",",list.stream().map(StorefrontService::stable).toList())+"]";
  if(x instanceof Map<?,?> m){var keys=m.keySet().stream().map(String.class::cast).sorted().toList();return "{"+String.join(",",keys.stream().map(k->stable(k)+":"+stable(m.get(k))).toList())+"}";}
  return new ObjectMapper().writeValueAsString(x);
 }
 Map<String,Object> idempotent(Member a,String key,String path,Map<String,Object>b,Function<Allocator,Map<String,Object>> action){
  if(key==null||key.isEmpty()||key.length()>100)fail(422,"INVALID");
  String dg;
  try{dg=HexFormat.of().formatHex(MessageDigest.getInstance("SHA-256").digest(stable(List.of(path,b)).getBytes(StandardCharsets.UTF_8)));}catch(Exception e){throw new IllegalStateException(e);}
  // Coarse synthetic allocator row lock preserves exact rollback IDs; not native PG sequence/row-lock behavior.
  Allocator alloc=em.find(Allocator.class,1,LockModeType.PESSIMISTIC_WRITE);
  var old=em.createQuery("select r from SfReceipt r where r.actor=:actor and r.key=:key",Receipt.class).setParameter("actor",a.id).setParameter("key",key).getResultList();
  if(!old.isEmpty()){
   var r=old.getFirst();if(!r.digest.equals(dg))fail(409,"KEY_CONFLICT");
   @SuppressWarnings("unchecked") Map<String,Object> result=new ObjectMapper().readValue(r.result,Map.class);result.put("replayed",true);return result;
  }
  Map<String,Object> result=action.apply(alloc);
  Receipt r=new Receipt();r.actor=a.id;r.key=key;r.digest=dg;r.result=stable(result);em.persist(r);em.flush();
  Map<String,Object> response=new LinkedHashMap<>(result);response.put("replayed",false);return response;
 }
 boolean visible(Order d,Member a){return d!=null&&(d.owner.equals(a.id)||Set.of("STAFF","GATEWAY").contains(a.role));}
 Order target(Integer id,Member a){Order d=em.find(Order.class,id);if(!visible(d,a))fail(404,"MISSING_TARGET");return d;}
 Map<String,Object> renderOrder(Order d){return map("id",d.id,"owner",d.owner,"total",d.total,"paid",d.paid,"state",d.state,"reserved",d.reserved);}
 Map<String,Object> renderLine(Line l){return map("id",l.id,"order",l.orderId,"product",l.product,"qty",l.qty,"unitPrice",l.unitPrice);}
 public Map<String,Object> checkout(String auth,String key,Map<String,Object> input){
  Member a=actor(auth);
  validate(input,Map.of("owner",StorefrontService::integer,"product1",StorefrontService::integer,"qty1",range(1,1000)),Map.of("product2",nullable(StorefrontService::integer),"qty2",nullable(range(1,1000)),"product3",nullable(StorefrontService::integer),"qty3",nullable(range(1,1000))));
  Map<String,Object> b=map("product2",null,"qty2",null,"product3",null,"qty3",null);b.putAll(input);
  return idempotent(a,key,"/checkout",b,alloc->{
   if(!i(b,"owner").equals(a.id))fail(403,"FORBIDDEN");
   List<int[]> items=new ArrayList<>();
   for(int slot=1;slot<=3;slot++){
    Integer p=i(b,"product"+slot),q=i(b,"qty"+slot);
    if((p==null)!=(q==null))fail(422,"BAD_ITEMS");
    if(p!=null)items.add(new int[]{p,q});
   }
   if(i(b,"product2")==null&&i(b,"product3")!=null)fail(422,"BAD_ITEMS");
   items.sort(Comparator.comparingInt(z->z[0]));
   Set<Integer> seen=new HashSet<>();
   for(int[] item:items)if(!seen.add(item[0]))fail(422,"DUPLICATE_PRODUCT");
   long total=0;List<int[]> details=new ArrayList<>();
   for(int[] item:items){
    Product p=em.find(Product.class,item[0]);if(p==null)fail(404,"NO_SUCH_PRODUCT");
    if(em.createQuery("update SfProduct p set p.stock=p.stock-:q where p.id=:id and p.stock>=:q").setParameter("q",item[1]).setParameter("id",item[0]).executeUpdate()!=1)fail(409,"INSUFFICIENT_STOCK");
    total+=(long)item[1]*p.price;details.add(new int[]{item[0],item[1],p.price});
   }
   if(total>1000000000)fail(422,"INVALID");
   Order d=new Order();d.id=alloc.nextOrder++;d.owner=a.id;d.total=0;d.paid=0;d.state="PLACED";d.reserved=0;em.persist(d);em.flush();
   for(int[] detail:details){Line l=new Line();l.id=alloc.nextLine++;l.orderId=d.id;l.product=detail[0];l.qty=detail[1];l.unitPrice=detail[2];em.persist(l);}
   em.flush();
   if(em.createQuery("update SfOrder d set d.total=:total,d.reserved=1 where d.id=:id and d.state='PLACED' and d.reserved=0 and d.total=0").setParameter("total",(int)total).setParameter("id",d.id).executeUpdate()!=1)fail(409,"INVALID_STATE");
   return map("id",d.id,"total",total,"lines",details.size());
  });
 }
 public Map<String,Object> probe(String auth,Map<String,Object>b){
  actor(auth);validate(b,Map.of("payload",x->true),Map.of());return map("payload",b.get("payload"));
 }
 void payTransition(Integer id,Integer amount,Member a){
  if(!a.role.equals("GATEWAY"))fail(403,"FORBIDDEN");target(id,a);
  if(em.createQuery("update SfOrder d set d.state='PAID',d.paid=d.paid+:amount where d.id=:id and d.state='PLACED' and d.reserved=1 and d.total=:amount").setParameter("amount",amount).setParameter("id",id).executeUpdate()!=1)fail(409,"INVALID_STATE");
 }
 public Map<String,Object> payment(String auth,String key,Map<String,Object>b){
  Member a=actor(auth);validate(b,Map.of("order",StorefrontService::integer,"ledgerAmount",range(1,1000000000),"payAmount",range(1,1000000000),"providerRef",text(60)),Map.of());
  return idempotent(a,key,"/payment-callback",b,alloc->{
   if(!a.role.equals("GATEWAY"))fail(403,"FORBIDDEN");Order d=target(i(b,"order"),a);
   if(!d.total.equals(i(b,"ledgerAmount")))fail(403,"FORBIDDEN");
   if(!em.createQuery("select p.id from SfPayment p where p.providerRef=:ref",Integer.class).setParameter("ref",str(b,"providerRef")).getResultList().isEmpty())fail(409,"ALREADY_EXISTS");
   Payment p=new Payment();p.id=alloc.nextPayment++;p.orderId=d.id;p.amount=i(b,"ledgerAmount");p.providerRef=str(b,"providerRef");em.persist(p);em.flush();
   payTransition(d.id,i(b,"payAmount"),a);return map("id",d.id);
  });
 }
 public Map<String,Object> directPay(String auth,Integer id,String key,Map<String,Object>b){
  Member a=actor(auth);validate(b,Map.of("amount",range(1,1000000000)),Map.of());
  return idempotent(a,key,"/orders/"+id+"/pay",b,alloc->{payTransition(id,i(b,"amount"),a);return map("id",id);});
 }
 public Map<String,Object> ship(String auth,Integer id,String key,Map<String,Object>b){
  Member a=actor(auth);validate(b,Map.of(),Map.of());
  return idempotent(a,key,"/orders/"+id+"/ship",b,alloc->{
   if(!a.role.equals("STAFF"))fail(403,"FORBIDDEN");target(id,a);
   if(em.createQuery("update SfOrder d set d.state='SHIPPED' where d.id=:id and d.state='PAID'").setParameter("id",id).executeUpdate()!=1)fail(409,"INVALID_STATE");
   return map("id",id);
  });
 }
 public Map<String,Object> cancel(String auth,Integer id,String key,Map<String,Object>b){
  Member a=actor(auth);validate(b,Map.of(),Map.of());
  return idempotent(a,key,"/orders/"+id+"/cancel",b,alloc->{
   Order d=target(id,a);if(!d.owner.equals(a.id)&&!a.role.equals("STAFF"))fail(403,"FORBIDDEN");
   if(em.createQuery("update SfOrder d set d.state='CANCELLED' where d.id=:id and d.reserved=1 and d.state in ('PLACED','PAID')").setParameter("id",id).executeUpdate()!=1)fail(409,"INVALID_STATE");
   int restored=0;
   for(Object[] r:em.createQuery("select l.product,sum(l.qty) from SfLine l where l.orderId=:id group by l.product order by l.product",Object[].class).setParameter("id",id).getResultList()){
    int qty=((Number)r[1]).intValue();
    em.createQuery("update SfProduct p set p.stock=p.stock+:qty where p.id=:id").setParameter("qty",qty).setParameter("id",r[0]).executeUpdate();restored+=qty;
   }
   // Paid ledger remains. No refund or external service call.
   return map("id",id,"restored",restored);
  });
 }
 public List<Map<String,Object>> orders(String auth,Integer id){
  Member a=actor(auth);
  var q=em.createQuery("select d from SfOrder d"+(id==null?"":" where d.id=:id")+" order by d.id",Order.class);
  if(id!=null)q.setParameter("id",id);
  return q.getResultList().stream().filter(d->visible(d,a)).map(this::renderOrder).toList();
 }
 public Map<String,Object> empty(String auth,String key,Map<String,Object>b){
  Member a=actor(auth);validate(b,Map.of("owner",StorefrontService::integer,"total",StorefrontService::integer,"paid",StorefrontService::integer,"state",choice("PLACED","PAID","SHIPPED","CANCELLED"),"reserved",x->x instanceof Boolean),Map.of());
  return idempotent(a,key,"/orders",b,alloc->{
   if(!a.id.equals(i(b,"owner")))fail(404,"MISSING_TARGET");
   if(i(b,"total")!=0||i(b,"paid")!=0||!str(b,"state").equals("PLACED")||(Boolean)b.get("reserved"))fail(403,"FORBIDDEN");
   Order d=new Order();d.id=alloc.nextOrder++;d.owner=a.id;d.total=0;d.paid=0;d.state="PLACED";d.reserved=0;em.persist(d);em.flush();return map("id",d.id);
  });
 }
 public List<Map<String,Object>> lines(String auth,Integer id){
  Member a=actor(auth);Order d=id==null?null:em.find(Order.class,id);
  if(d==null||(!d.owner.equals(a.id)&&!a.role.equals("STAFF")))return List.of();
  return em.createQuery("select l from SfLine l where l.orderId=:id order by l.id",Line.class).setParameter("id",id).getResultList().stream().map(this::renderLine).toList();
 }
 public Map<String,Object> addLine(String auth,String key,Map<String,Object>b){
  Member a=actor(auth);validate(b,Map.of("order",StorefrontService::integer,"product",StorefrontService::integer,"qty",range(1,1000),"unitPrice",range(0,1000000)),Map.of());
  return idempotent(a,key,"/lines",b,alloc->{
   Order d=target(i(b,"order"),a);Product p=em.find(Product.class,i(b,"product"));if(p==null)fail(404,"MISSING_TARGET");
   if(!d.owner.equals(a.id)||!d.state.equals("PLACED")||d.reserved!=0||d.total!=0||!p.price.equals(i(b,"unitPrice")))fail(403,"FORBIDDEN");
   Line l=new Line();l.id=alloc.nextLine++;l.orderId=d.id;l.product=p.id;l.qty=i(b,"qty");l.unitPrice=i(b,"unitPrice");em.persist(l);em.flush();return map("id",l.id);
  });
 }
 public List<Map<String,Object>> products(String auth,Integer id){
  Member a=actor(auth);var q=em.createQuery("select p from SfProduct p"+(id==null?"":" where p.id=:id")+" order by p.id",Product.class);
  if(id!=null)q.setParameter("id",id);
  return q.getResultList().stream().map(p->map("id",p.id,"sku",p.sku,"stock",p.stock,"price",p.price,"cost",a.role.equals("STAFF")?p.cost:null)).toList();
 }
 public Map<String,Object> receive(String auth,Integer id,String key,Map<String,Object>b){
  Member a=actor(auth);validate(b,Map.of("qty",range(1,100000)),Map.of());
  return idempotent(a,key,"/products/"+id+"/receive",b,alloc->{
   if(!a.role.equals("STAFF"))fail(403,"FORBIDDEN");
   if(em.createQuery("update SfProduct p set p.stock=p.stock+:qty where p.id=:id").setParameter("qty",i(b,"qty")).setParameter("id",id).executeUpdate()!=1)fail(404,"MISSING_TARGET");
   return map("id",id);
  });
 }
 public Map<String,Object> internal(String auth){actor(auth);fail(404,"NOT_EXPOSED");return null;}
 public Map<String,Object> receipt(String auth,String key){
  Member a=actor(auth);var old=em.createQuery("select r from SfReceipt r where r.actor=:actor and r.key=:key",Receipt.class).setParameter("actor",a.id).setParameter("key",key).getResultList();
  if(old.isEmpty())fail(404,"MISSING_TARGET");
  return map("committed",true,"result",new ObjectMapper().readValue(old.getFirst().result,Map.class));
 }
}
