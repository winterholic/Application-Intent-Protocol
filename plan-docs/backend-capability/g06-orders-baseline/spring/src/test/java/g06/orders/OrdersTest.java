package g06.orders;
import java.nio.file.*;
import java.net.URI;
import java.net.http.*;
import java.util.*;
import java.util.concurrent.*;
import java.time.Duration;
import org.junit.jupiter.api.Test;
import static org.junit.jupiter.api.Assertions.*;
import org.springframework.boot.SpringApplication;
import org.springframework.jdbc.core.JdbcTemplate;
import tools.jackson.databind.*;
class OrdersTest {
 final ObjectMapper json=new ObjectMapper();
 Map<String,Object> map(Object...kv){Map<String,Object> m=new LinkedHashMap<>();for(int i=0;i<kv.length;i+=2)m.put((String)kv[i],kv[i+1]);return m;}
 Map<String,Object> state(JdbcTemplate db){
  Map<String,Object> s=new LinkedHashMap<>();
  s.put("members",db.queryForList("select id,name from g_member order by id"));
  s.put("products",db.queryForList("select id,sku,stock,price from g_product order by id"));
  s.put("orders",db.queryForList("select id,owner_id as owner,total,placed from g_order order by id"));
  s.put("lines",db.queryForList("select id,order_id as \"order\",product_id as product,qty,unit_price as \"unitPrice\" from g_line order by id"));
  s.put("receipts",db.queryForList("select actor_id as actor,receipt_key as \"key\",request_digest,result from g_receipt order by id"));
  return s;
 }
 JsonNode oracle(JdbcTemplate db){return json.valueToTree(state(db));}
 void allocator(JdbcTemplate db,int orders,int lines){
  assertEquals(orders+1,db.queryForObject("select next_order from g_allocator where id=1",Integer.class));
  assertEquals(lines+1,db.queryForObject("select next_line from g_allocator where id=1",Integer.class));
 }
 HttpResponse<String> request(HttpClient client,int port,JsonNode r)throws Exception{
  var req=HttpRequest.newBuilder(URI.create("http://127.0.0.1:"+port+r.get("path").asText())).timeout(Duration.ofSeconds(15));
  if(!r.get("actor").isNull())req.header("Authorization","Bearer fixture:"+r.get("actor").asText());
  if(r.has("key"))req.header("Idempotency-Key",r.get("key").asText());
  var body=HttpRequest.BodyPublishers.noBody();
  if(r.has("json")){req.header("Content-Type","application/json");body=HttpRequest.BodyPublishers.ofString(json.writeValueAsString(r.get("json")));}
  return client.send(req.method(r.get("method").asText(),body).build(),HttpResponse.BodyHandlers.ofString());
 }
 void reset(JdbcTemplate db,JsonNode seed){
  db.update("delete from g_receipt");db.update("delete from g_line");db.update("delete from g_order");
  for(JsonNode p:seed.get("products"))db.update("update g_product set stock=? where id=?",p.get("stock").asInt(),p.get("id").asInt());
  db.update("update g_allocator set next_order=1,next_line=1 where id=1");
  assertEquals(seed,oracle(db));allocator(db,0,0);
 }
 record Outcome(JsonNode request,int status,JsonNode body){}
 @SuppressWarnings("unchecked") void concurrentGroup(JdbcTemplate db,HttpClient client,int port,JsonNode seed,JsonNode group)throws Exception{
  reset(db,seed);
  var barrier=new CyclicBarrier(6);var futures=new ArrayList<Future<Outcome>>();
  try(var executor=Executors.newFixedThreadPool(6)){
   for(JsonNode r:group.get("requests"))futures.add(executor.submit(()->{barrier.await(10,TimeUnit.SECONDS);var response=request(client,port,r);return new Outcome(r,response.statusCode(),json.readTree(response.body()));}));
   var outcomes=new ArrayList<Outcome>();for(var f:futures)outcomes.add(f.get(20,TimeUnit.SECONDS));
   var wins=outcomes.stream().filter(x->x.status==200).toList();
   var loses=outcomes.stream().filter(x->x.status!=200).toList();
   assertEquals(2,wins.size());assertEquals(4,loses.size());
   for(var x:loses){assertEquals(409,x.status);assertEquals(json.valueToTree(map("detail",map("code","INVALID_STATE"))),x.body);}
   Map<String,Object> exp=json.convertValue(seed,Map.class);
   int product=group.get("product").asInt();
   ((List<Map<String,Object>>)exp.get("products")).get(product-1).put("stock",0);
   List<Map<String,Object>> orders=(List<Map<String,Object>>)exp.get("orders"),lines=(List<Map<String,Object>>)exp.get("lines"),receipts=(List<Map<String,Object>>)exp.get("receipts");
   for(var x:wins){
    assertFalse(x.body.get("replayed").asBoolean());
    var made=x.body.get("created");assertEquals(2,made.size());
    assertEquals("Order",made.get(0).get("resource").asText());assertEquals("OrderLine",made.get(1).get("resource").asText());
    int oid=made.get(0).get("id").asInt(),lid=made.get(1).get("id").asInt(),uid=x.request.get("uid").asInt();
    orders.add(map("id",oid,"owner",uid,"total",20,"placed",1));
    lines.add(map("id",lid,"order",oid,"product",product,"qty",2,"unitPrice",10));
    String result=String.format("{\"created\": [{\"id\": %d, \"resource\": \"Order\"}, {\"id\": %d, \"resource\": \"OrderLine\"}], \"replayed\": false}",oid,lid);
    receipts.add(map("actor",uid,"key",x.request.get("key").asText(),"request_digest",x.request.get("digest").asText(),"result",result));
   }
   orders.sort(Comparator.comparingInt(r->(Integer)r.get("id")));lines.sort(Comparator.comparingInt(r->(Integer)r.get("id")));receipts.sort(Comparator.comparing(r->(String)r.get("key")));
   Map<String,Object> actual=state(db);((List<Map<String,Object>>)actual.get("receipts")).sort(Comparator.comparing(r->(String)r.get("key")));
   assertEquals(json.valueToTree(exp),json.valueToTree(actual));
   assertEquals(List.of(1,2),orders.stream().map(r->r.get("id")).toList());assertEquals(List.of(1,2),lines.stream().map(r->r.get("id")).toList());allocator(db,2,2);
   System.out.println("PASS A7 "+(group.get("first").asBoolean()?"take-first":"lines-first")+" six concurrent HTTP arrivals, exactly 2 success, 4 refusal, stock0 and full state");
  }
 }
 @Test void sharedAndConcurrentCases()throws Exception{
  try(var ctx=SpringApplication.run(OrdersApp.class,"--server.port=0","--server.address=127.0.0.1")){
   JdbcTemplate db=ctx.getBean(JdbcTemplate.class);int port=Objects.requireNonNull(ctx.getEnvironment().getProperty("local.server.port",Integer.class));assertTrue(port>0);
   JsonNode data=json.readTree(Files.readString(Path.of("expected.json")));JsonNode seed=data.get("initial");
   assertEquals(seed,oracle(db));assertEquals(21,data.get("cases").size());allocator(db,0,0);
   var ids=new HashSet<String>();var client=HttpClient.newBuilder().connectTimeout(Duration.ofSeconds(5)).build();
   for(JsonNode c:data.get("cases")){
    JsonNode r=c.get("request"),exp=c.get("state");var response=request(client,port,r);
    String id=r.get("id").asText();assertTrue(ids.add(id),"duplicate id");
    assertEquals(r.get("status").asInt(),response.statusCode(),id+" status "+response.body());assertEquals(r.get("body"),json.readTree(response.body()),id+" body");
    assertEquals(exp,oracle(db),id+" independent SQL state");allocator(db,exp.get("orders").size(),exp.get("lines").size());
    System.out.println("PASS "+id+" http+body+full-state");
   }
   assertEquals(21,ids.size());assertEquals(2,data.get("groups").size());
   for(JsonNode group:data.get("groups"))concurrentGroup(db,client,port,seed,group);
  }
 }
}
