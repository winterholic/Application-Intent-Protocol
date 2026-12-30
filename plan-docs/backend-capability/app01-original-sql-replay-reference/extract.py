# Extract exact tagged SQL from pinned source lines; replace only interpolation markers by positional binds.
import re,json
from pathlib import Path
D=Path(__file__).parent;lines=(D/'source/src/server/repo.ts').read_text().splitlines()
spec={'share':(208,208,['sharing','userId','SEASON']),
 'refresh_read':(246,246,['u.id']),
 'refresh_totals':(257,260,['u.id','u.id','u.id']),
 'lock_owned':(265,265,['visitId','userId']),
 'delete_visit':(281,281,['visitId']),
 'dec_count':(282,282,['u.id']),
 'first_replay':(307,307,['input.nonce','slug']),
 'share_lock':(310,310,['slug']),
 'second_replay':(313,313,['input.nonce','u.id']),
 'count_guest':(318,318,['u.id','input.guestHash']),
 'new_uuid':(320,320,[]),
 'already_counted':(328,328,['u.id','input.guestHash']),
 'insert_visit':(331,336,['id','u.id','input.guestName','input.anonymous','tx.json(input.answers)','plan.score','input.ornamentId','input.message','plan.resultLine','tx.json(plan.reasons as unknown as postgres.JSONValue)','PLACEMENT_VERSION',"flagged ? 'hidden' : 'visible'",'flagged','input.guestHash','input.nonce','rarity','gift','counted','!!input.messagePrivate && !!input.message']),
 'inc_count':(337,337,['u.id']),
 'read_inserted':(339,339,['id']),
 'replay_result_rows':(344,344,['v.universe_id'])}
out={}
for name,(lo,hi,expect) in spec.items():
 src='\n'.join(lines[lo-1:hi]);parts=src.split('`');assert len(parts)>=3,(name,src)
 sql=parts[1];binds=re.findall(r'\$\{(.*?)\}',sql);assert binds==expect,(name,binds)
 i=[0]
 def sub(m):i[0]+=1;return '$'+str(i[0])
 out[name]={'lines':[lo,hi],'original':sql,'sql':re.sub(r'\$\{(.*?)\}',sub,sql),'binds':binds}
(D/'source-sql.json').write_text(json.dumps(out,ensure_ascii=False,indent=2));print('EXACT',len(out),'tagged statements')
