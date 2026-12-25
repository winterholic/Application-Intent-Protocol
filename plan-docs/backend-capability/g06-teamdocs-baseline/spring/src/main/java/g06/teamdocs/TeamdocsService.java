package g06.teamdocs;
import jakarta.persistence.*;
import org.springframework.stereotype.Service;
import org.springframework.transaction.annotation.Transactional;
import java.util.*;
import java.util.function.Predicate;
@Service
@Transactional
public class TeamdocsService {
 @PersistenceContext EntityManager em;
 private static final Map<String,Integer> PRINCIPALS=Map.of("Bearer fixture:ann",1,"Bearer fixture:ben",2,"Bearer fixture:cat",3,"Bearer fixture:dan",4,"Bearer fixture:eve",5,"Bearer fixture:fay",6);
 static class Refusal extends RuntimeException{private static final long serialVersionUID=1L; final int status; final String code;Refusal(int s,String c){status=s;code=c;}}
 static void fail(int s,String c){throw new Refusal(s,c);}
 static Map<String,Object> map(Object...kv){Map<String,Object> r=new LinkedHashMap<>();for(int i=0;i<kv.length;i+=2)r.put((String)kv[i],kv[i+1]);return r;}
 int actor(String auth){Integer a=auth==null?null:PRINCIPALS.get(auth);if(a==null||em.find(User.class,a)==null)fail(401,"UNAUTHENTICATED");return a;}
 String role(Integer org,Integer user){return em.createQuery("select m.role from TdMembership m where m.org=:org and m.user=:user",String.class).setParameter("org",org).setParameter("user",user).getResultList().stream().findFirst().orElse(null);}
 boolean admin(Integer org,int a){String r=role(org,a);return "OWNER".equals(r)||"ADMIN".equals(r);}
 boolean ownerAdmin(Doc d,int a){return d.owner==a||admin(d.org,a);}
 String grant(Doc d,int a){return em.createQuery("select s.permission from TdShare s where s.doc=:doc and s.grantee=:user",String.class).setParameter("doc",d.id).setParameter("user",a).getResultList().stream().findFirst().orElse(null);}
 boolean canRead(Doc d,int a){return ownerAdmin(d,a)||(role(d.org,a)!=null&&(d.state.equals("PUBLISHED")||grant(d,a)!=null));}
 boolean canEdit(Doc d,int a){return ownerAdmin(d,a)||(role(d.org,a)!=null&&"EDIT".equals(grant(d,a)));}
 Doc targetDoc(Integer id,int a){Doc d=em.find(Doc.class,id);if(d==null||!canRead(d,a))fail(404,"MISSING_TARGET");return d;}
 boolean visibleShare(Share s,Doc d,int a){return ownerAdmin(d,a)||(s.grantee==a&&role(d.org,a)!=null);}
 long editorCount(Doc d){return em.createQuery("select count(s) from TdShare s where s.doc=:doc and s.permission='EDIT'",Long.class).setParameter("doc",d.id).getSingleResult();}
 static boolean integer(Object x){return x instanceof Integer;}
 static Predicate<Object> range(int lo,int hi){return x->integer(x)&&(Integer)x>=lo&&(Integer)x<=hi;}
 static Predicate<Object> text(int max,int min){return x->x instanceof String s&&min<=s.length()&&s.length()<=max;}
 static Predicate<Object> nullable(Predicate<Object> p){return x->x==null||p.test(x);}
 static Predicate<Object> literal(Object v){return v::equals;}
 static Predicate<Object> choice(Object...values){return x->Arrays.asList(values).contains(x);}
 static void validate(Map<String,Object>b,Map<String,Predicate<Object>> required,Map<String,Predicate<Object>> optional){
  if(b==null||!b.keySet().containsAll(required.keySet()))fail(422,"INVALID");
  for(var e:b.entrySet()){
   var fn=required.getOrDefault(e.getKey(),optional.get(e.getKey()));
   if(fn==null||!fn.test(e.getValue()))fail(422,"INVALID");
  }
 }
 static Integer i(Map<String,Object>b,String k){return (Integer)b.get(k);}
 static String str(Map<String,Object>b,String k){return (String)b.get(k);}
 Map<String,Object> renderDoc(Doc d,int a){
  return map("id",d.id,"org",d.org,"owner",d.owner,"title",d.title,"body",d.body,"internalNote",ownerAdmin(d,a)?d.internalNote:null,"state",d.state,"version",d.version,"editorCount",editorCount(d));
 }
 Map<String,Object> renderShare(Share s){return map("id",s.id,"doc",s.doc,"grantee",s.grantee,"grant",s.permission);}
 public List<Map<String,Object>> orgs(String auth){
  int a=actor(auth);
  return em.createQuery("select o from TdOrg o where exists(select m.id from TdMembership m where m.org=o.id and m.user=:actor) order by o.id",Org.class).setParameter("actor",a).getResultList().stream().map(o->map("id",o.id,"name",o.name)).toList();
 }
 public List<Map<String,Object>> users(String auth){
  int a=actor(auth);
  return em.createQuery("select u from TdUser u order by u.id",User.class).getResultList().stream().map(u->map("id",u.id,"email",u.id==a?u.email:null)).toList();
 }
 public Map<String,Object> createMembership(String auth,Map<String,Object>b){
  int a=actor(auth);validate(b,Map.of("org",TeamdocsService::integer,"user",TeamdocsService::integer,"role",choice("OWNER","ADMIN","MEMBER")),Map.of());
  if(!admin(i(b,"org"),a)||!str(b,"role").equals("MEMBER"))fail(403,"FORBIDDEN");
  if(em.find(User.class,i(b,"user"))==null)fail(404,"MISSING_TARGET");
  if(role(i(b,"org"),i(b,"user"))!=null)fail(409,"ALREADY_EXISTS");
  Membership m=new Membership();m.org=i(b,"org");m.user=i(b,"user");m.role="MEMBER";em.persist(m);em.flush();return map("id",m.id);
 }
 public Map<String,Object> membership(String auth,Integer id,String action){
  int a=actor(auth);Membership m=em.find(Membership.class,id);
  if(m==null||(m.user!=a&&!admin(m.org,a)))fail(404,"MISSING_TARGET");
  if(action.equals("promote")){
   if(!"OWNER".equals(role(m.org,a)))fail(403,"FORBIDDEN");
   if(!m.role.equals("MEMBER"))fail(409,"INVALID_STATE");
   if(em.createQuery("update TdMembership m set m.role='ADMIN' where m.id=:id and m.role='MEMBER'").setParameter("id",id).executeUpdate()!=1)fail(409,"INVALID_STATE");
  }else if(action.equals("leave")){
   if(m.user!=a)fail(403,"FORBIDDEN");
   if(!Set.of("MEMBER","ADMIN").contains(m.role))fail(409,"INVALID_STATE");
   em.remove(m);em.flush();
  }else if(action.equals("remove")){
   if(!admin(m.org,a))fail(403,"FORBIDDEN");
   if(!m.role.equals("MEMBER"))fail(409,"INVALID_STATE");
   em.remove(m);em.flush();
  }else fail(422,"INVALID");
  return map("id",id);
 }
 public List<Map<String,Object>> docs(String auth,Integer id){
  int a=actor(auth);
  var q=em.createQuery("select d from TdDoc d"+(id==null?"":" where d.id=:id")+" order by d.id",Doc.class);
  if(id!=null)q.setParameter("id",id);
  return q.getResultList().stream().filter(d->canRead(d,a)).map(d->renderDoc(d,a)).toList();
 }
 public Map<String,Object> createDoc(String auth,Map<String,Object>b){
  int a=actor(auth);
  validate(b,Map.of("org",TeamdocsService::integer,"owner",TeamdocsService::integer,"title",text(120,1),"body",text(4000,0),"state",literal("DRAFT"),"version",literal(0)),Map.of("internalNote",nullable(text(500,1))));
  if(i(b,"owner")!=a||role(i(b,"org"),a)==null)fail(403,"FORBIDDEN");
  Doc d=new Doc();d.org=i(b,"org");d.owner=a;d.title=str(b,"title");d.body=str(b,"body");d.internalNote=str(b,"internalNote");d.state="DRAFT";d.version=0;em.persist(d);em.flush();return map("id",d.id);
 }
 public Map<String,Object> transition(String auth,Integer id,String action,Map<String,Object>b){
  int a=actor(auth);Doc d=targetDoc(id,a);
  if(action.equals("publish")||action.equals("unpublish")){
   if(action.equals("publish")&&!ownerAdmin(d,a))fail(403,"FORBIDDEN");
   if(action.equals("unpublish")&&!admin(d.org,a))fail(403,"FORBIDDEN");
   String old=action.equals("publish")?"DRAFT":"PUBLISHED",next=action.equals("publish")?"PUBLISHED":"DRAFT";
   if(!d.state.equals(old))fail(409,"INVALID_STATE");
   if(em.createQuery("update TdDoc d set d.state=:next,d.version=d.version+1 where d.id=:id and d.state=:old").setParameter("next",next).setParameter("id",id).setParameter("old",old).executeUpdate()!=1)fail(409,"INVALID_STATE");
  }else if(action.equals("edit")){
   validate(b,Map.of("version",range(0,1000000)),Map.of("title",text(120,1),"body",text(4000,0)));
   if(b.size()==1)fail(422,"INVALID");
   if(!canEdit(d,a))fail(403,"FORBIDDEN");
   if(em.createQuery("update TdDoc d set d.title=:title,d.body=:body,d.version=d.version+1 where d.id=:id and d.version=:version")
    .setParameter("title",b.getOrDefault("title",d.title)).setParameter("body",b.getOrDefault("body",d.body)).setParameter("id",id).setParameter("version",i(b,"version")).executeUpdate()!=1)fail(409,"CONFLICT");
  }else if(action.equals("annotate")){
   validate(b,Map.of("version",range(0,1000000),"internalNote",nullable(text(500,1))),Map.of());
   if(!ownerAdmin(d,a))fail(403,"FORBIDDEN");
   if(em.createQuery("update TdDoc d set d.internalNote=:note,d.version=d.version+1 where d.id=:id and d.version=:version")
    .setParameter("note",b.get("internalNote")).setParameter("id",id).setParameter("version",i(b,"version")).executeUpdate()!=1)fail(409,"CONFLICT");
  }else fail(422,"INVALID");
  return map("id",id);
 }
 public List<Map<String,Object>> shares(String auth,Integer doc){
  int a=actor(auth);if(doc==null)fail(422,"INVALID");
  Doc d=em.find(Doc.class,doc);if(d==null)return List.of();
  return em.createQuery("select s from TdShare s where s.doc=:doc order by s.id",Share.class).setParameter("doc",doc).getResultList().stream().filter(s->visibleShare(s,d,a)).map(this::renderShare).toList();
 }
 public Map<String,Object> createShare(String auth,Map<String,Object>b){
  int a=actor(auth);validate(b,Map.of("doc",TeamdocsService::integer,"grantee",TeamdocsService::integer,"grant",choice("VIEW","EDIT")),Map.of());
  Doc d=targetDoc(i(b,"doc"),a);
  if(!ownerAdmin(d,a)||i(b,"grantee")==a||role(d.org,i(b,"grantee"))==null)fail(403,"FORBIDDEN");
  if(grant(d,i(b,"grantee"))!=null)fail(409,"ALREADY_EXISTS");
  Share s=new Share();s.doc=d.id;s.grantee=i(b,"grantee");s.permission=str(b,"grant");em.persist(s);em.flush();return map("id",s.id);
 }
 public Map<String,Object> shareTransition(String auth,Integer id,String action,Map<String,Object>b){
  int a=actor(auth);Share s=em.find(Share.class,id);if(s==null)fail(404,"MISSING_TARGET");
  Doc d=em.find(Doc.class,s.doc);
  if(!visibleShare(s,d,a))fail(404,"MISSING_TARGET");
  if(!ownerAdmin(d,a))fail(403,"FORBIDDEN");
  if(action.equals("regrant")){
   validate(b,Map.of("grant",choice("VIEW","EDIT")),Map.of());
   s.permission=str(b,"grant");em.flush();
  }else if(action.equals("revoke")){em.remove(s);em.flush();}
  else fail(422,"INVALID");
  return map("id",id);
 }
 public Map<String,Object> detail(String auth,Integer id){
  int a=actor(auth);Doc d=targetDoc(id,a);User u=em.find(User.class,d.owner);
  var shares=em.createQuery("select s from TdShare s where s.doc=:doc order by s.id",Share.class).setParameter("doc",id).getResultList().stream().filter(s->visibleShare(s,d,a)).map(this::renderShare).toList();
  return map("id",d.id,"title",d.title,"editorCount",editorCount(d),"owner",map("id",u.id,"name",u.name),"shares",shares);
 }
}
