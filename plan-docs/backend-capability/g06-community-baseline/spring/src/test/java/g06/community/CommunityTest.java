package g06.community;
import java.nio.file.*;
import java.net.URI;
import java.net.http.*;
import java.util.*;
import java.time.Duration;
import org.junit.jupiter.api.Test;
import static org.junit.jupiter.api.Assertions.*;
import org.springframework.boot.SpringApplication;
import org.springframework.jdbc.core.JdbcTemplate;
import tools.jackson.databind.*;
class CommunityTest {
 final ObjectMapper json=new ObjectMapper();
 JsonNode oracle(JdbcTemplate db){
  Map<String,Object> s=new LinkedHashMap<>();
  s.put("members",db.queryForList("select id,name,role from g_member order by id"));
  s.put("boards",db.queryForList("select id,name from g_board order by id"));
  s.put("posts",db.queryForList("select id,board_id as board,author_id as author,title,body,status,views,version,published from g_post order by id"));
  s.put("comments",db.queryForList("select id,post_id as post,author_id as author,body,hidden from g_comment order by id"));
  s.put("reactions",db.queryForList("select id,post_id as post,member_id as member,score from g_reaction order by id"));
  s.put("view_receipts",db.queryForList("select actor_id as actor,receipt_key as \"key\",post_id as post from g_view_receipt order by id"));
  return json.valueToTree(s);
 }
 @Test void sharedCases() throws Exception {
  // Real Spring application context + HTTP server; no Spring test Mockito lifecycle.
  try(var ctx=SpringApplication.run(CommunityApp.class,"--server.port=0","--server.address=127.0.0.1")){
   JdbcTemplate db=ctx.getBean(JdbcTemplate.class);
   int port=Objects.requireNonNull(ctx.getEnvironment().getProperty("local.server.port",Integer.class));
   assertTrue(port>0);
   JsonNode data=json.readTree(Files.readString(Path.of("expected.json")));
   assertEquals(data.get("initial"),oracle(db));
   assertEquals(68,data.get("cases").size());
   var ids=new HashSet<String>();
   var client=HttpClient.newBuilder().connectTimeout(Duration.ofSeconds(5)).build();
   for(JsonNode c:data.get("cases")){
    JsonNode r=c.get("request");
    var req=HttpRequest.newBuilder(URI.create("http://127.0.0.1:"+port+r.get("path").asText())).timeout(Duration.ofSeconds(5));
    if(!r.get("actor").isNull())req.header("Authorization","Bearer fixture:"+r.get("actor").asText());
    if(r.has("key"))req.header("Idempotency-Key",r.get("key").asText());
    var body=HttpRequest.BodyPublishers.noBody();
    if(r.has("json")){req.header("Content-Type","application/json");body=HttpRequest.BodyPublishers.ofString(json.writeValueAsString(r.get("json")));}
    var response=client.send(req.method(r.get("method").asText(),body).build(),HttpResponse.BodyHandlers.ofString());
    String id=r.get("id").asText();assertTrue(ids.add(id),"duplicate id");
    assertEquals(r.get("status").asInt(),response.statusCode(),id+" status "+response.body());
    assertEquals(r.get("body"),json.readTree(response.body()),id+" body");
    assertEquals(c.get("state"),oracle(db),id+" independent SQL state");
    System.out.println("PASS "+id+" http+body+full-state");
   }
   assertEquals(68,ids.size());
  }
 }
}
