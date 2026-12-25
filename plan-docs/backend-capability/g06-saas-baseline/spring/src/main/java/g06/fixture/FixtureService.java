package g06.fixture;
import jakarta.persistence.*;
import org.springframework.stereotype.Service;
import org.springframework.transaction.annotation.Transactional;
import java.util.*;
import java.util.function.Predicate;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import tools.jackson.databind.ObjectMapper;

@Service
@Transactional
public class FixtureService {
 @PersistenceContext EntityManager em;
 private static final Map<String,Integer> ACTORS=Map.of("Bearer fixture:alice",1,"Bearer fixture:bob",2,"Bearer fixture:vera",3,"Bearer fixture:carol",4,"Bearer fixture:dave",5);
 static class Refusal extends RuntimeException { final int status; final String code; Refusal(int s,String c){status=s;code=c;} }
 static void fail(int status,String code){throw new Refusal(status,code);}
 static Map<String,Object> map(Object... entries){Map<String,Object> m=new LinkedHashMap<>();for(int i=0;i<entries.length;i+=2)m.put((String)entries[i],entries[i+1]);return m;}
 Member actor(String auth){Member a=auth==null?null:em.find(Member.class,ACTORS.getOrDefault(auth,-1));if(a==null)fail(401,"UNAUTHENTICATED");return a;}
 boolean admin(Member a){return Set.of("OWNER","ADMIN").contains(a.role);}
 void writer(Member a){if(!admin(a)&&!a.role.equals("MEMBER"))fail(403,"FORBIDDEN");}
 boolean visible(Member a,Integer id){return em.createQuery("select m.id from Member m where m.id=:id and m.org=:org",Integer.class).setParameter("id",id).setParameter("org",a.org).getResultList().size()==1;}
 static boolean integer(Object x){return x instanceof Integer;}
 static Predicate<Object> range(int lo,int hi){return x->integer(x)&&(Integer)x>=lo&&(Integer)x<=hi;}
 static Predicate<Object> text(int max){return x->x instanceof String s&&!s.isEmpty()&&s.length()<=max;}
 static Predicate<Object> nullable(Predicate<Object> f){return x->x==null||f.test(x);}
 static Predicate<Object> literal(Object v){return v::equals;}
 static void validate(Map<String,Object> b,Map<String,Predicate<Object>> req,Map<String,Predicate<Object>> opt){
  if(b==null||!b.keySet().containsAll(req.keySet()))fail(422,"INVALID");
  for(var e:b.entrySet()){var fn=req.getOrDefault(e.getKey(),opt.get(e.getKey()));if(fn==null||!fn.test(e.getValue()))fail(422,"INVALID");}
 }
 static Integer i(Map<String,Object>b,String k){return (Integer)b.get(k);}
 static String s(Map<String,Object>b,String k){return (String)b.get(k);}
 public List<Map<String,Object>> orgs(String auth){
  Member a=actor(auth);
  return em.createQuery("select o from Org o where o.id=:id",Org.class).setParameter("id",a.org).getResultList().stream().map(o->map("id",o.id,"name",o.name)).toList();
 }
 public List<Map<String,Object>> users(String auth){
  Member a=actor(auth);
  return em.createQuery("select m from Member m where m.org=:org order by m.id",Member.class).setParameter("org",a.org).getResultList().stream().map(m->map("id",m.id,"name",m.name,"email",admin(a)||a.id.equals(m.id)?m.email:null)).toList();
 }
 public List<Map<String,Object>> tasks(String auth,Integer id){
  Member a=actor(auth);
  var q=em.createQuery("select t from Task t where t.org=:org"+(id==null?"":" and t.id=:id")+" order by t.id",Task.class).setParameter("org",a.org);
  if(id!=null)q.setParameter("id",id);
  return q.getResultList().stream().map(t->map("id",t.id,"title",t.title,"description",t.description,"assignee",t.assignee,"priority",t.priority,"version",t.version)).toList();
 }
 public Map<String,Object> createProject(String auth,Map<String,Object>b){
  Member a=actor(auth);
  validate(b,Map.of("org",FixtureService::integer,"name",text(100),"owner",FixtureService::integer,"status",literal("ACTIVE"),"version",literal(0)),Map.of());
  if(!admin(a)||!a.org.equals(i(b,"org"))||!a.id.equals(i(b,"owner")))fail(403,"FORBIDDEN");
  Project p=new Project();p.org=i(b,"org");p.name=s(b,"name");p.owner=i(b,"owner");p.status=s(b,"status");p.version=i(b,"version");em.persist(p);em.flush();return map("id",p.id);
 }
 public Map<String,Object> createTask(String auth,Map<String,Object>b){
  Member a=actor(auth);
  validate(b,Map.of("org",FixtureService::integer,"project",FixtureService::integer,"title",text(200),"creator",FixtureService::integer,"status",literal("TODO"),"priority",range(1,5),"version",literal(0)),
           Map.of("description",nullable(x->x instanceof String),"assignee",nullable(FixtureService::integer)));
  writer(a);if(!a.org.equals(i(b,"org"))||!a.id.equals(i(b,"creator")))fail(403,"FORBIDDEN");
  if(em.createQuery("select p.id from Project p where p.id=:id and p.org=:org",Integer.class).setParameter("id",i(b,"project")).setParameter("org",a.org).getResultList().isEmpty())fail(404,"MISSING_TARGET");
  if(i(b,"assignee")!=null&&!visible(a,i(b,"assignee")))fail(404,"MISSING_TARGET");
  Task t=new Task();t.org=i(b,"org");t.project=i(b,"project");t.title=s(b,"title");t.description=s(b,"description");t.assignee=i(b,"assignee");t.creator=i(b,"creator");t.status=s(b,"status");t.priority=i(b,"priority");t.version=i(b,"version");em.persist(t);em.flush();return map("id",t.id);
 }
 public Map<String,Object> edit(String auth,Integer id,String key,Map<String,Object> b){
  Member a=actor(auth);
  validate(b,Map.of("version",range(0,1000000)),Map.of("title",text(200),"description",nullable(x->x instanceof String),"assignee",nullable(FixtureService::integer),"priority",range(1,5)));
  int version=i(b,"version");var patch=new TreeMap<>(b);patch.remove("version");
  if(patch.isEmpty()||(key!=null&&(key.isEmpty()||key.length()>100)))fail(422,"INVALID");
  String digest;
  try{digest=HexFormat.of().formatHex(MessageDigest.getInstance("SHA-256").digest(new ObjectMapper().writeValueAsString(List.of(id,version,patch)).getBytes(StandardCharsets.UTF_8)));}catch(Exception e){throw new IllegalStateException(e);}
  Task row=em.createQuery("select t from Task t where t.id=:id and t.org=:org",Task.class).setParameter("id",id).setParameter("org",a.org).getResultStream().findFirst().orElse(null);
  if(row==null)fail(404,"MISSING_TARGET");
  writer(a);if(!admin(a)&&!a.id.equals(row.creator)&&!a.id.equals(row.assignee))fail(403,"FORBIDDEN");
  if(i(patch,"assignee")!=null&&!visible(a,i(patch,"assignee")))fail(404,"MISSING_TARGET");
  if(key!=null){
   var rec=em.createQuery("select r from Receipt r where r.actor=:actor and r.key=:key",Receipt.class).setParameter("actor",a.id).setParameter("key",key).getResultList();
   if(!rec.isEmpty()){var r=rec.getFirst();if(!r.digest.equals(digest))fail(409,"KEY_CONFLICT");return map("id",r.resultTask,"version",r.resultVersion,"replayed",true);}
  }
  if(row.status.equals("DONE"))fail(409,"STATE");if(row.version!=version)fail(409,"CONFLICT");
  int n=em.createQuery("update Task t set t.title=:title,t.description=:description,t.assignee=:assignee,t.priority=:priority,t.version=t.version+1 where t.id=:id and t.org=:org and t.version=:version")
   .setParameter("title",patch.getOrDefault("title",row.title)).setParameter("description",patch.getOrDefault("description",row.description)).setParameter("assignee",patch.getOrDefault("assignee",row.assignee)).setParameter("priority",patch.getOrDefault("priority",row.priority))
   .setParameter("id",id).setParameter("org",a.org).setParameter("version",version).executeUpdate();
  if(n!=1)fail(409,"CONFLICT");
  if(key!=null){Receipt r=new Receipt();r.actor=a.id;r.key=key;r.digest=digest;r.resultTask=id;r.resultVersion=version+1;em.persist(r);em.flush();}
  return map("id",id,"version",version+1,"replayed",false);
 }
}
