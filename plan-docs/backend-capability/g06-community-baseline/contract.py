"""Independent community contract construction/expected-state oracle."""
import copy,json
from pathlib import Path

def seed():
    return {"members":[dict(id=1,name="Mia",role="USER"),dict(id=2,name="Noah",role="USER"),dict(id=3,name="Mod",role="MODERATOR")],
            "boards":[dict(id=1,name="General"),dict(id=2,name="Tech")],"posts":[],"comments":[],"reactions":[],"view_receipts":[]}
def cases():
    out=[]
    def add(id,source,actor,method,path,status,body,effect=None,**kw):
        out.append(dict(id=id,source=source,actor=actor,method=method,path=path,status=status,body=body,effect=effect,**kw))
    def read(id,source,actor,path,body): add(id,source,actor,"GET",path,200,body)
    def deny(id,source,actor,method,path,status,code,**kw): add(id,source,actor,method,path,status,{"detail":{"code":code}},**kw)
    def write(id,source,actor,path,body,effect,**kw): add(id,source,actor,"POST",path,200,body,effect,**kw)
    lc="draft-publish-hide-restore-lifecycle"
    vc="views-counter-and-cursor-feed"
    ca="comments-offset-aggregates-count-vs-sum"
    ts="moderation-revokes-public-comment-paths-and-restores-visible-only"
    def postrow(i,status="DRAFT",views=0): return dict(id=i,status=status,views=views)
    for i in range(1,7):
        data=dict(board=1 if i<=4 else 2,author=1,title=f"post {i-1}",body="b",status="DRAFT",views=0,version=0)
        write(f"draft-{i}",lc,"mia","/posts",{"id":i},{"append":"posts","row":dict(id=i,published=0,**data)},json=data)
    read("reader-no-drafts",lc,"noah","/posts",[])
    read("anon-no-drafts","draft-visibility-author-only",None,"/posts",[])
    read("author-drafts",lc,"mia","/posts",[postrow(i) for i in range(1,7)])
    read("mod-drafts","draft-visibility-author-only","mod","/posts",[postrow(i) for i in range(1,7)])
    deny("foreign-publish",lc,"noah","POST","/posts/publish",404,"MISSING_TARGET",json={"ids":[1]})
    write("bulk-publish",lc,"mia","/posts/publish",{"affected":5},{"patch":"posts","ids":[1,2,3,4,5],"set":{"status":"PUBLISHED","version":1,"published":1}},json={"ids":[1,2,3,4,5]})
    visible=[postrow(i,"PUBLISHED") for i in range(1,6)]
    read("reader-published",lc,"noah","/posts",visible)
    read("anon-published",lc,None,"/posts",visible)
    deny("mixed-publish-rollback","draft-to-published-bulk-transition","mia","POST","/posts/publish",409,"INVALID_STATE",json={"ids":[6,1]})
    deny("reader-hide",lc,"noah","POST","/posts/hide",403,"FORBIDDEN",json={"ids":[2]})
    write("mod-hide",lc,"mod","/posts/hide",{"affected":1},{"patch":"posts","ids":[2],"set":{"status":"HIDDEN","version":2}},json={"ids":[2]})
    read("reader-hidden",lc,"noah","/posts",[r for r in visible if r["id"]!=2])
    read("owner-hidden",lc,"mia","/posts?id=2",[postrow(2,"HIDDEN")])
    write("mod-restore",lc,"mod","/posts/restore",{"affected":1},{"patch":"posts","ids":[2],"set":{"status":"PUBLISHED","version":3}},json={"ids":[2]})
    for i,n in ((3,3),(4,2),(5,2)):
        for k in range(1,n+1):
            key=f"view-{i}-{k}"
            write(key,vc,"noah",f"/posts/{i}/view",{"id":i,"replayed":False},
                  {"view":{"post":i,"views":k,"key":key,"actor":2}},key=key)
    write("view-replay","views-counter-replay","noah","/posts/5/view",{"id":5,"replayed":True},None,key="view-5-2")
    deny("view-draft","views-counter-replay","noah","POST","/posts/6/view",404,"MISSING_TARGET",key="view-draft")
    read("cursor-1",vc,"noah","/posts?sort=views&limit=2",[postrow(3,"PUBLISHED",3),postrow(4,"PUBLISHED",2)])
    read("cursor-2",vc,"noah","/posts?sort=views&limit=2&after_views=2&after_id=4",[postrow(5,"PUBLISHED",2),postrow(1,"PUBLISHED")])
    read("cursor-3",vc,"noah","/posts?sort=views&limit=2&after_views=0&after_id=1",[postrow(2,"PUBLISHED")])
    read("filtered",vc,"noah","/posts?board=1&min_views=2&sort=views",[postrow(3,"PUBLISHED",3),postrow(4,"PUBLISHED",2)])
    deny("bad-cursor","budget-and-cursor-guard-negatives","noah","GET","/posts?sort=views&after_id=1",422,"BAD_CURSOR")
    deny("row-budget","budget-and-cursor-guard-negatives","noah","GET","/posts?limit=21",422,"BUDGET")
    for i in range(1,8):
        data=dict(post=1,author=2,body=f"c{i-1}",hidden=0)
        write(f"comment-{i}",ca,"noah","/comments",{"id":i},{"append":"comments","row":dict(id=i,**data)},json={**data,"hidden":False})
    deny("comment-draft",ca,"noah","POST","/comments",404,"MISSING_TARGET",json=dict(post=6,author=2,body="on draft",hidden=False))
    deny("comment-forged","comments-relations-and-count","noah","POST","/comments",403,"FORBIDDEN",json=dict(post=1,author=1,body="as Mia",hidden=False))
    for offset,ids in ((0,[1,2,3]),(3,[4,5,6]),(6,[7])):
        read(f"comment-offset-{offset}",ca,"noah",f"/comments?post=1&limit=3&offset={offset}",[dict(id=i,body=f"c{i-1}") for i in ids])
    def detail(n,score=None,reactions=0,comments=None,status="PUBLISHED"):
        return {"id":1,"status":status,"commentCount":n,"reactionCount":reactions,"scoreSum":score,
                "author":{"id":1,"name":"Mia"},"comments":[{"id":i} for i in (comments or [])]}
    read("relation-aggregate",ca,"noah","/posts/1/detail",detail(7,None,0,[1,2,3]))
    for actor,member,score,id in (("mia",1,5,1),("noah",2,3,2)):
        data=dict(post=1,member=member,score=score)
        write(f"reaction-{id}",ca,actor,"/reactions",{"id":id},{"append":"reactions","row":dict(id=id,**data)},json=data)
    deny("reaction-duplicate",ca,"noah","POST","/reactions",409,"ALREADY_EXISTS",json=dict(post=1,member=2,score=4))
    read("count-vs-sum",ca,"noah","/posts/1/detail",detail(7,3,2,[1,2,3]))
    read("moderator-sum","count-vs-sum-visibility-contract","mod","/posts/1/detail",detail(7,None,2,[1,2,3]))
    read("board-count",ca,None,"/boards",[dict(id=1,publishedCount=4),dict(id=2,publishedCount=1)])
    deny("comment-hide-not-author","comments-relations-and-count","mia","POST","/comments/7/hide",403,"FORBIDDEN")
    write("comment-hide","comments-relations-and-count","mod","/comments/7/hide",{"id":7},{"patch":"comments","ids":[7],"set":{"hidden":1}})
    read("visible-only-comment-count","comments-relations-and-count","noah","/posts/1/detail",detail(6,3,2,[1,2,3]))
    write("moderate-parent",ts,"mod","/posts/hide",{"affected":1},{"patch":"posts","ids":[1],"set":{"status":"HIDDEN","version":2}},json={"ids":[1]})
    for actor in ("noah",None,"mia"):
        read(f"revoked-comments-{actor or 'anon'}",ts,actor,"/comments?post=1",[])
    read("hidden-parent-nested",ts,"mia","/posts/1/detail",detail(6,None,0,[],status="HIDDEN"))
    deny("moderation-comment-write",ts,"noah","POST","/comments",404,"MISSING_TARGET",json=dict(post=1,author=2,body="during moderation",hidden=False))
    write("restore-parent",ts,"mod","/posts/restore",{"affected":1},{"patch":"posts","ids":[1],"set":{"status":"PUBLISHED","version":3}},json={"ids":[1]})
    for actor in ("noah",None,"mia"):
        read(f"restored-comments-{actor or 'anon'}",ts,actor,"/comments?post=1",[{ "id":i,"body":f"c{i-1}"} for i in range(1,7)])
    read("restored-visible-count",ts,"noah","/posts/1/detail",detail(6,3,2,[1,2,3]))
    return out

CASES=cases()
EXPECTED_IDS=tuple(c["id"] for c in CASES)
def expected_effect(state,effect):
    s=copy.deepcopy(state)
    if effect is None:return s
    if "append" in effect:s[effect["append"]].append(effect["row"])
    elif "patch" in effect:
        for row in s[effect["patch"]]:
            if row["id"] in effect["ids"]:row.update(effect["set"])
    elif "view" in effect:
        v=effect["view"]
        s["posts"][v["post"]-1]["views"]=v["views"]
        s["view_receipts"].append({k:v[k] for k in ("actor","key","post")})
    else:raise AssertionError("unknown effect")
    return s
def run_cases(request,oracle,selected=CASES):
    ids=tuple(c["id"] for c in selected)
    if ids!=EXPECTED_IDS or len(set(ids))!=len(ids):raise AssertionError("wrong case corpus")
    exp=seed()
    assert oracle()==exp,"seed differs"
    for c in selected:
        status,body=request(c);exp=expected_effect(exp,c["effect"])
        assert status==c["status"],(c["id"],status,c["status"],body)
        assert body==c["body"],(c["id"],body,c["body"])
        assert oracle()==exp,(c["id"],"complete DB state differs")
        print("PASS",c["id"],"http+body+full-state",flush=True)
    return ids
if __name__=="__main__":
    Path(__file__).with_name("cases.json").write_text(json.dumps({"basis":"3af20bff90e8e179f794501f7a6ae7682d868e06","pins":{"community.aip":"751c8d9351b6e88d75772f78d80a9934a0966a22","scenario.py":"9c788d54ab1a977eaf92086a40de300c9df00de2","scenario.ts":"cb9d6f68184bd05ef94ab5cb34259c96fc6f11d6","seed.sql":"86a7d4d4f61834373bac8bb8d980466b4d5cd4df"},"cases":CASES},indent=2))
    print(len(CASES))
