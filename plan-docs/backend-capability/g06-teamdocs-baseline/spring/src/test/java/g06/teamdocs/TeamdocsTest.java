package g06.teamdocs;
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
class TeamdocsTest {
 final ObjectMapper json=new ObjectMapper();
 JsonNode oracle(JdbcTemplate db){
  Map<String,Object> s=new LinkedHashMap<>();
  s.put("users",db.queryForList("select id,name,email from g_user order by id"));
  s.put("orgs",db.queryForList("select id,name from g_org order by id"));
  s.put("memberships",db.queryForList("select id,org_id as org,user_id as \"user\",role from g_membership order by id"));
  s.put("docs",db.queryForList("select id,org_id as org,owner_id as owner,title,body,internal_note as \"internalNote\",state,version from g_doc order by id"));
  s.put("shares",db.queryForList("select id,doc_id as doc,grantee_id as grantee,\"grant\" as \"grant\" from g_doc_share order by id"));
  return json.valueToTree(s);
 }
 @Test void sharedCases() throws Exception {
  try(var ctx=SpringApplication.run(TeamdocsApp.class,"--server.port=0","--server.address=127.0.0.1")){
   JdbcTemplate db=ctx.getBean(JdbcTemplate.class);
   int port=Objects.requireNonNull(ctx.getEnvironment().getProperty("local.server.port",Integer.class));assertTrue(port>0);
   JsonNode data=json.readTree(Files.readString(Path.of("expected.json")));
   assertEquals(data.get("initial"),oracle(db));
   assertEquals(84,data.get("cases").size());
   var ids=new HashSet<String>();
   var client=HttpClient.newBuilder().connectTimeout(Duration.ofSeconds(5)).build();
   for(JsonNode c:data.get("cases")){
    JsonNode r=c.get("request");
    var req=HttpRequest.newBuilder(URI.create("http://127.0.0.1:"+port+r.get("path").asText())).timeout(Duration.ofSeconds(5));
    if(!r.get("actor").isNull())req.header("Authorization","Bearer fixture:"+r.get("actor").asText());
    var body=HttpRequest.BodyPublishers.noBody();
    if(r.has("json")){req.header("Content-Type","application/json");body=HttpRequest.BodyPublishers.ofString(json.writeValueAsString(r.get("json")));}
    var response=client.send(req.method(r.get("method").asText(),body).build(),HttpResponse.BodyHandlers.ofString());
    String id=r.get("id").asText();assertTrue(ids.add(id),"duplicate id");
    assertEquals(r.get("status").asInt(),response.statusCode(),id+" status "+response.body());
    assertEquals(r.get("body"),json.readTree(response.body()),id+" body");
    assertEquals(c.get("state"),oracle(db),id+" independent SQL state");
    System.out.println("PASS "+id+" http+body+full-state");
   }
   assertEquals(84,ids.size());
  }
 }
}
