package g06.storefront;
import java.nio.file.*;
import java.net.URI;
import java.net.http.*;
import java.util.*;
import java.util.concurrent.*;
import java.util.concurrent.atomic.AtomicInteger;
import java.time.Duration;
import org.junit.jupiter.api.Test;
import static org.junit.jupiter.api.Assertions.*;
import org.springframework.boot.SpringApplication;
import org.springframework.jdbc.core.JdbcTemplate;
import tools.jackson.databind.*;
class StorefrontTest {
 final ObjectMapper json=new ObjectMapper();
 Map<String,Object> map(Object...kv){Map<String,Object> m=new LinkedHashMap<>();for(int i=0;i<kv.length;i+=2)m.put((String)kv[i],kv[i+1]);return m;}
 JsonNode oracle(JdbcTemplate db){
  Map<String,Object> s=new LinkedHashMap<>();
  s.put("members",db.queryForList("select id,name,role from g_member order by id"));
  s.put("products",db.queryForList("select id,sku,stock,price,cost from g_product order by id"));
  s.put("orders",db.queryForList("select id,owner_id as owner,total,paid,state,reserved from g_order order by id"));
  s.put("lines",db.queryForList("select id,order_id as \"order\",product_id as product,qty,unit_price as \"unitPrice\" from g_line order by id"));
  s.put("payments",db.queryForList("select id,order_id as \"order\",amount,provider_ref as \"providerRef\" from g_payment order by id"));
  var receipts=db.queryForList("select actor_id as actor,receipt_key as \"key\",request_digest,result from g_receipt order by id");
  for(var r:receipts)r.put("result",json.readTree((String)r.get("result")));
  s.put("receipts",receipts);
  return json.valueToTree(s);
 }
 void allocator(JdbcTemplate db,JsonNode exp){
  assertEquals(exp.get("orders").size()+1,db.queryForObject("select next_order from g_allocator where id=1",Integer.class));
  assertEquals(exp.get("lines").size()+1,db.queryForObject("select next_line from g_allocator where id=1",Integer.class));
  assertEquals(exp.get("payments").size()+1,db.queryForObject("select next_payment from g_allocator where id=1",Integer.class));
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
  db.update("delete from g_receipt");db.update("delete from g_payment");db.update("delete from g_line");db.update("delete from g_order");
  for(JsonNode p:seed.get("products"))db.update("update g_product set stock=? where id=?",p.get("stock").asInt(),p.get("id").asInt());
  db.update("update g_allocator set next_order=1,next_line=1,next_payment=1 where id=1");
  assertEquals(seed,oracle(db));allocator(db,seed);
 }
 void expect(HttpClient client,int port,JsonNode req,int status,JsonNode body)throws Exception{
  var got=request(client,port,req);assertEquals(status,got.statusCode(),got.body());assertEquals(body,json.readTree(got.body()));
 }
 record Outcome(JsonNode request,int status,JsonNode body){}
 void group(JdbcTemplate db,HttpClient client,int port,JsonNode seed,JsonNode g)throws Exception{
  reset(db,seed);
  if(!g.get("setup").isNull())expect(client,port,g.get("setup").get("request"),200,g.get("setup").get("body"));
  int n=g.get("requests").size();
  var barrier=new CyclicBarrier(n);var futures=new ArrayList<Future<Outcome>>();
  try(var executor=Executors.newFixedThreadPool(n)){
   for(JsonNode req:g.get("requests"))futures.add(executor.submit(()->{barrier.await(10,TimeUnit.SECONDS);var got=request(client,port,req);return new Outcome(req,got.statusCode(),json.readTree(got.body()));}));
   var outcomes=new ArrayList<Outcome>();for(var f:futures)outcomes.add(f.get(20,TimeUnit.SECONDS));
   var wins=outcomes.stream().filter(o->o.status==200).sorted(Comparator.comparingInt(o->o.body.get("id").asInt())).toList();
   var losses=outcomes.stream().filter(o->o.status!=200).toList();assertEquals(g.get("successes").asInt(),wins.size());assertEquals(n-wins.size(),losses.size());
   for(var x:losses){assertEquals(409,x.status);assertEquals(json.valueToTree(map("detail",map("code",g.get("error").asText()))),x.body);}
   var winnerKey=String.join(",",wins.stream().map(x->x.request.get("key").asText()).toList());
   // Independent expected state variants for all possible winner orders were generated before execution.
   JsonNode chosen=g.get("variants").get(winnerKey);assertNotNull(chosen,"unexpected winners");
   for(var x:wins)assertEquals(chosen.get("responses").get(x.request.get("key").asText()),x.body);
   assertEquals(chosen.get("state"),oracle(db));allocator(db,chosen.get("state"));
   System.out.println("PASS "+g.get("name").asText()+" simultaneous HTTP arrivals + exact winning state");
  }
 }
 void lostAck(JdbcTemplate db,HttpClient client,int port,JsonNode seed,JsonNode x)throws Exception{
  reset(db,seed);expect(client,port,x.get("setup").get("request"),200,x.get("setup").get("body"));
  AtomicInteger submitted=new AtomicInteger();
  assertThrows(TimeoutException.class,()->{submitted.incrementAndGet();request(client,port,x.get("callback"));throw new TimeoutException("synthetic client discards successful response");});
  // Unknown to this harness, explicitly query local synthetic receipt, no automatic retry.
  assertEquals(1,submitted.get());
  expect(client,port,x.get("lookup"),200,json.valueToTree(map("committed",true,"result",map("id",1))));
  expect(client,port,x.get("foreign"),404,json.valueToTree(map("detail",map("code","MISSING_TARGET"))));
  assertEquals(x.get("state"),oracle(db));allocator(db,x.get("state"));assertEquals(1,submitted.get());
  System.out.println("PASS local lost-ack UNKNOWN → explicit actor receipt → committed, no retry");
 }
 @Test void sharedCasesAndSeparateControls()throws Exception{
  try(var ctx=SpringApplication.run(StorefrontApp.class,"--server.port=0","--server.address=127.0.0.1")){
   JdbcTemplate db=ctx.getBean(JdbcTemplate.class);int port=Objects.requireNonNull(ctx.getEnvironment().getProperty("local.server.port",Integer.class));assertTrue(port>0);
   JsonNode data=json.readTree(Files.readString(Path.of("expected.json")));JsonNode seed=data.get("initial");assertEquals(seed,oracle(db));allocator(db,seed);
   assertEquals(76,data.get("cases").size());var ids=new HashSet<String>();var client=HttpClient.newBuilder().connectTimeout(Duration.ofSeconds(5)).build();
   for(JsonNode c:data.get("cases")){
    JsonNode r=c.get("request"),exp=c.get("state");String id=r.get("id").asText();assertTrue(ids.add(id),"duplicate id");
    var got=request(client,port,r);assertEquals(r.get("status").asInt(),got.statusCode(),id+" status "+got.body());assertEquals(r.get("body"),json.readTree(got.body()),id+" body");
    assertEquals(exp,oracle(db),id+" independent SQL state");allocator(db,exp);
    System.out.println("PASS "+id+" http+body+full-state");
   }
   assertEquals(76,ids.size());assertEquals(3,data.get("groups").size());
   for(JsonNode group:data.get("groups"))group(db,client,port,seed,group);
   lostAck(db,client,port,seed,data.get("unknown"));
  }
 }
}
