package g06.community;
import jakarta.persistence.*;
import org.springframework.stereotype.Service;
import org.springframework.transaction.annotation.Transactional;
import java.util.*;
import java.util.function.Predicate;
@Service
@Transactional
public class CommunityService {
 @PersistenceContext EntityManager em;
 private static final Map<String,Integer> PRINCIPALS=Map.of("Bearer fixture:mia",1,"Bearer fixture:noah",2,"Bearer fixture:mod",3);
 static class Refusal extends RuntimeException{private static final long serialVersionUID=1L;final int status;final String code;Refusal(int s,String c){status=s;code=c;}}
 static void fail(int s,String c){throw new Refusal(s,c);}
 static Map<String,Object> map(Object...kv){Map<String,Object> r=new LinkedHashMap<>();for(int i=0;i<kv.length;i+=2)r.put((String)kv[i],kv[i+1]);return r;}
 Member actor(String auth){if(auth==null)return null;Member a=em.find(Member.class,PRINCIPALS.getOrDefault(auth,-1));if(a==null)fail(401,"UNAUTHENTICATED");return a;}
 void require(Member a){if(a==null)fail(401,"UNAUTHENTICATED");}
 boolean mod(Member a){return a!=null&&"MODERATOR".equals(a.role);}
 Integer actorId(Member a){return a==null?null:a.id;}
 boolean visible(Post p,Member a){return p!=null&&("PUBLISHED".equals(p.status)||mod(a)||(a!=null&&p.author.equals(a.id)));}
 Post visiblePost(Integer id,Member a){Post p=em.find(Post.class,id);if(!visible(p,a))fail(404,"MISSING_TARGET");return p;}
 boolean published(Integer id){return !em.createQuery("select p.id from Post p where p.id=:id and p.status='PUBLISHED'",Integer.class).setParameter("id",id).getResultList().isEmpty();}
 static boolean integer(Object x){return x instanceof Integer;}
 static Predicate<Object> range(int lo,int hi){return x->integer(x)&&(Integer)x>=lo&&(Integer)x<=hi;}
 static Predicate<Object> text(int max){return x->x instanceof String s&&!s.isEmpty()&&s.length()<=max;}
 static Predicate<Object> literal(Object v){return v::equals;}
 static void validate(Map<String,Object> b,Map<String,Predicate<Object>> required){
  if(b==null||!b.keySet().equals(required.keySet()))fail(422,"INVALID");
  for(var e:b.entrySet())if(!required.get(e.getKey()).test(e.getValue()))fail(422,"INVALID");
 }
 static Integer i(Map<String,Object> b,String k){return (Integer)b.get(k);}
 static String str(Map<String,Object> b,String k){return (String)b.get(k);}
 public List<Map<String,Object>> posts(String auth,Integer id,Integer board,Integer minViews,String sort,Integer limit,Integer av,Integer aid){
  Member a=actor(auth);
  if(limit<1||limit>20)fail(422,"BUDGET");
  if(!Set.of("id","views").contains(sort))fail(422,"INVALID");
  if((av==null)!=(aid==null)||(aid!=null&&!sort.equals("views")))fail(422,"BAD_CURSOR");
  StringBuilder jpql=new StringBuilder("select p from Post p where (p.status='PUBLISHED'");
  if(mod(a))jpql.append(" or 1=1");
  else if(a!=null)jpql.append(" or p.author=:actor");
  jpql.append(")");
  if(id!=null)jpql.append(" and p.id=:id");
  if(board!=null)jpql.append(" and p.board=:board");
  if(minViews!=null)jpql.append(" and p.views>=:minViews");
  if(aid!=null)jpql.append(" and (p.views<:av or (p.views=:av and p.id>:aid))");
  jpql.append(sort.equals("views")?" order by p.views desc,p.id asc":" order by p.id");
  var q=em.createQuery(jpql.toString(),Post.class);
  if(a!=null&&!mod(a))q.setParameter("actor",a.id);
  if(id!=null)q.setParameter("id",id);if(board!=null)q.setParameter("board",board);if(minViews!=null)q.setParameter("minViews",minViews);
  if(aid!=null)q.setParameter("av",av).setParameter("aid",aid);
  return q.setMaxResults(limit).getResultList().stream().map(p->map("id",p.id,"status",p.status,"views",p.views)).toList();
 }
 public Map<String,Object> createPost(String auth,Map<String,Object>b){
  Member a=actor(auth);require(a);
  validate(b,Map.of("board",CommunityService::integer,"author",CommunityService::integer,"title",text(200),"body",x->x instanceof String,"status",literal("DRAFT"),"views",literal(0),"version",literal(0)));
  if(!a.id.equals(i(b,"author")))fail(403,"FORBIDDEN");
  if(em.find(Board.class,i(b,"board"))==null)fail(404,"MISSING_TARGET");
  Post p=new Post();p.board=i(b,"board");p.author=a.id;p.title=str(b,"title");p.body=str(b,"body");p.status="DRAFT";p.views=0;p.version=0;p.published=0;em.persist(p);em.flush();return map("id",p.id);
 }
 public Map<String,Object> transition(String auth,String action,Map<String,Object>b){
  Member a=actor(auth);require(a);
  if(!Set.of("publish","hide","restore").contains(action))fail(422,"INVALID");
  validate(b,Map.of("ids",x->x instanceof List<?> ids&&ids.size()>=1&&ids.size()<=20&&ids.stream().allMatch(CommunityService::integer)));
  var ids=(List<?>)b.get("ids");
  if(new HashSet<>(ids).size()!=ids.size()||(action.equals("restore")&&ids.size()!=1))fail(422,"INVALID");
  String old=action.equals("publish")?"DRAFT":action.equals("hide")?"PUBLISHED":"HIDDEN";
  String next=action.equals("hide")?"HIDDEN":"PUBLISHED";
  for(Object raw:ids){
   Integer pk=(Integer)raw;Post p=visiblePost(pk,a);
   if(action.equals("publish")&&!p.author.equals(a.id))fail(403,"FORBIDDEN");
   if(!action.equals("publish")&&!mod(a))fail(403,"FORBIDDEN");
   if(!p.status.equals(old))fail(409,"INVALID_STATE");
   String query="update Post p set p.status=:next,p.version=p.version+1"+(action.equals("publish")?",p.published=1":"")+" where p.id=:id and p.status=:old";
   if(em.createQuery(query).setParameter("next",next).setParameter("id",pk).setParameter("old",old).executeUpdate()!=1)fail(409,"INVALID_STATE");
  }
  return map("affected",ids.size());
 }
 public Map<String,Object> view(String auth,Integer id,String key){
  Member a=actor(auth);require(a);
  if(key==null||key.isEmpty()||key.length()>100)fail(422,"INVALID");
  if(!published(id))fail(404,"MISSING_TARGET");
  var existing=em.createQuery("select r from ViewReceipt r where r.actor=:actor and r.key=:key",ViewReceipt.class).setParameter("actor",a.id).setParameter("key",key).getResultList();
  if(!existing.isEmpty()){
   if(!existing.getFirst().post.equals(id))fail(409,"KEY_CONFLICT");
   return map("id",id,"replayed",true);
  }
  if(em.createQuery("update Post p set p.views=p.views+1 where p.id=:id and p.status='PUBLISHED'").setParameter("id",id).executeUpdate()!=1)fail(409,"INVALID_STATE");
  ViewReceipt r=new ViewReceipt();r.actor=a.id;r.key=key;r.post=id;em.persist(r);em.flush();
  return map("id",id,"replayed",false);
 }
 public List<Map<String,Object>> comments(String auth,Integer post,Integer limit,Integer offset){
  actor(auth);if(post==null)fail(422,"INVALID");if(limit<1||limit>100||offset<0||offset>200)fail(422,"BUDGET");
  return em.createQuery("select c from Comment c where c.post=:post and c.hidden=0 and exists (select p.id from Post p where p.id=c.post and p.status='PUBLISHED') order by c.id",Comment.class)
   .setParameter("post",post).setFirstResult(offset).setMaxResults(limit).getResultList().stream().map(c->map("id",c.id,"body",c.body)).toList();
 }
 public Map<String,Object> createComment(String auth,Map<String,Object>b){
  Member a=actor(auth);require(a);
  validate(b,Map.of("post",CommunityService::integer,"author",CommunityService::integer,"body",text(2000),"hidden",literal(false)));
  if(!a.id.equals(i(b,"author")))fail(403,"FORBIDDEN");
  if(!published(i(b,"post")))fail(404,"MISSING_TARGET");
  Comment c=new Comment();c.post=i(b,"post");c.author=a.id;c.body=str(b,"body");c.hidden=0;em.persist(c);em.flush();return map("id",c.id);
 }
 public Map<String,Object> hideComment(String auth,Integer id){
  Member a=actor(auth);require(a);
  Comment c=em.find(Comment.class,id);
  if(c==null||c.hidden!=0||!published(c.post))fail(404,"MISSING_TARGET");
  if(!a.id.equals(c.author)&&!mod(a))fail(403,"FORBIDDEN");
  if(em.createQuery("update Comment c set c.hidden=1 where c.id=:id and c.hidden=0").setParameter("id",id).executeUpdate()!=1)fail(409,"INVALID_STATE");
  return map("id",id);
 }
 public Map<String,Object> createReaction(String auth,Map<String,Object>b){
  Member a=actor(auth);require(a);
  validate(b,Map.of("post",CommunityService::integer,"member",CommunityService::integer,"score",range(1,5)));
  if(!a.id.equals(i(b,"member")))fail(403,"FORBIDDEN");
  if(!published(i(b,"post")))fail(404,"MISSING_TARGET");
  if(!em.createQuery("select r.id from Reaction r where r.post=:post and r.member=:member",Integer.class).setParameter("post",i(b,"post")).setParameter("member",a.id).getResultList().isEmpty())fail(409,"ALREADY_EXISTS");
  Reaction r=new Reaction();r.post=i(b,"post");r.member=a.id;r.score=i(b,"score");em.persist(r);em.flush();return map("id",r.id);
 }
 public Map<String,Object> detail(String auth,Integer id){
  Member a=actor(auth);Post p=visiblePost(id,a);
  Long commentCount=em.createQuery("select count(c) from Comment c where c.post=:post and c.hidden=0",Long.class).setParameter("post",id).getSingleResult();
  long reactionCount=0;Long score=null;List<Map<String,Object>> children=List.of();
  if(p.status.equals("PUBLISHED")){
   reactionCount=em.createQuery("select count(r) from Reaction r where r.post=:post",Long.class).setParameter("post",id).getSingleResult();
   if(a!=null)score=em.createQuery("select sum(r.score) from Reaction r where r.post=:post and r.member=:member",Long.class).setParameter("post",id).setParameter("member",a.id).getSingleResult();
   children=em.createQuery("select c from Comment c where c.post=:post and c.hidden=0 order by c.id",Comment.class).setParameter("post",id).setMaxResults(3).getResultList().stream().map(c->map("id",c.id)).toList();
  }
  Member author=em.find(Member.class,p.author);
  return map("id",id,"status",p.status,"commentCount",commentCount,"reactionCount",reactionCount,"scoreSum",score,"author",map("id",author.id,"name",author.name),"comments",children);
 }
 public List<Map<String,Object>> boards(String auth){
  actor(auth);
  Map<Integer,Long> counts=new HashMap<>();
  for(Object[] r:em.createQuery("select p.board,count(p) from Post p where p.status='PUBLISHED' group by p.board",Object[].class).getResultList())counts.put((Integer)r[0],(Long)r[1]);
  return em.createQuery("select b from Board b order by b.id",Board.class).getResultList().stream().map(b->map("id",b.id,"publishedCount",counts.getOrDefault(b.id,0L))).toList();
 }
}
