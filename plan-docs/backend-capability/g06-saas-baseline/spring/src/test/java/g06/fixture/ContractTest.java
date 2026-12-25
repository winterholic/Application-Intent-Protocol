package g06.fixture;
import java.nio.file.*;
import java.net.URI;
import java.net.http.*;
import java.util.*;
import java.time.Duration;
import org.junit.jupiter.api.Test;
import static org.junit.jupiter.api.Assertions.*;
import org.springframework.beans.factory.annotation.Autowired;
import org.springframework.boot.test.context.SpringBootTest;
import org.springframework.boot.test.web.server.LocalServerPort;
import org.springframework.jdbc.core.JdbcTemplate;
import tools.jackson.databind.*;
@SpringBootTest(webEnvironment=SpringBootTest.WebEnvironment.RANDOM_PORT)
class ContractTest {
 @Autowired JdbcTemplate db;
 @LocalServerPort int port;
 final ObjectMapper json=new ObjectMapper();
 JsonNode oracle(){
  Map<String,Object> s=new LinkedHashMap<>();
  s.put("orgs",db.queryForList("select id,name from g_org order by id"));
  s.put("users",db.queryForList("select id,org_id as org,name,email,role from g_member order by id"));
  s.put("projects",db.queryForList("select id,org_id as org,name,status,owner_id as owner,version from g_project order by id"));
  s.put("tasks",db.queryForList("select id,org_id as org,project_id as project,title,description,assignee_id as assignee,creator_id as creator,status,priority,version from g_task order by id"));
  s.put("receipts",db.queryForObject("select count(*) from g_receipt",Integer.class));
  return json.valueToTree(s);
 }
 @Test void sharedCases() throws Exception {
  JsonNode data=json.readTree(Files.readString(Path.of("expected.json")));
  assertEquals(data.get("initial"),oracle());
  assertEquals(19,data.get("cases").size());
  var client=HttpClient.newBuilder().connectTimeout(Duration.ofSeconds(5)).build();
  for(JsonNode c:data.get("cases")){
   var r=c.get("request");
   var req=HttpRequest.newBuilder(URI.create("http://127.0.0.1:"+port+r.get("path").asText())).timeout(Duration.ofSeconds(5));
   if(!r.get("actor").isNull())req.header("Authorization","Bearer fixture:"+r.get("actor").asText());
   if(r.has("key"))req.header("Idempotency-Key",r.get("key").asText());
   var body=HttpRequest.BodyPublishers.noBody();
   if(r.has("json")){req.header("Content-Type","application/json");body=HttpRequest.BodyPublishers.ofString(json.writeValueAsString(r.get("json")));}
   var response=client.send(req.method(r.get("method").asText(),body).build(),HttpResponse.BodyHandlers.ofString());
   String id=r.get("id").asText();
   assertEquals(r.get("status").asInt(),response.statusCode(),id+" status "+response.body());
   assertEquals(r.get("body"),json.readTree(response.body()),id+" body");
   assertEquals(c.get("state"),oracle(),id+" SQL oracle");
   System.out.println("PASS "+id+" http+body+full-business-state");
  }
  assertEquals(1,db.queryForObject("select count(*) from g_receipt where actor_id=1 and receipt_key='py-replay' and result_task=2 and result_version=3",Integer.class));
 }
}
