import sqlite3,json,os
from contextlib import contextmanager
# BEGIN backend_glue
def db():
    c=sqlite3.connect(os.environ['FIXTURE_DB'],timeout=10)
    c.row_factory=sqlite3.Row
    c.execute('PRAGMA foreign_keys=ON')
    return c
@contextmanager
def transaction():
    c=db()
    try:
        c.execute('BEGIN IMMEDIATE')
        yield c
        c.commit()
    except:
        c.rollback()
        raise
    finally:c.close()
def canonical(x):return json.dumps(x,sort_keys=True,separators=(',',':'))
class Refusal(Exception):
    def __init__(self,code):self.code=code
# END backend_glue
# BEGIN mixed_policy_data
def prior(c,actor,key,request):
    old=c.execute('SELECT request,result FROM idem WHERE principal=? AND key=?',(actor,key)).fetchone()
    if old is None:return None
    if old['request']!=canonical(request):raise Refusal('IDEMPOTENCY_MISMATCH')
    return {**json.loads(old['result']),'replayed':True}
def record(c,actor,key,request,result):
    c.execute('INSERT INTO idem VALUES(?,?,?,?)',(actor,key,canonical(request),canonical(result)))
def make_request(actor,key,req):
    with transaction() as c:
        old=prior(c,actor,key,req)
        if old:return old
        if actor not in (1,2) or req['owner']!=actor or not c.execute('SELECT id FROM stock WHERE id=?',(req['stock'],)).fetchone():raise Refusal('FORBIDDEN')
        cid=c.execute('INSERT INTO request_unit(owner_id,stock_id,qty) VALUES(?,?,?)',(actor,req['stock'],req['qty'])).lastrowid
        r={'ok':True,'id':cid}
        record(c,actor,key,req,r)
        return r
def quote(actor,rid):
    with db() as c:
        req=c.execute('SELECT * FROM request_unit WHERE id=? AND owner_id=?',(rid,actor)).fetchone()
        if not req:raise Refusal('FORBIDDEN')
        old=c.execute('SELECT * FROM order_unit WHERE request_id=?',(rid,)).fetchone()
        if old:return {'request':rid,'owner':old['owner_id'],'stock':old['stock_id'],'qty':old['qty'],'unitQuote':old['unit_quote'],'quoteTotal':old['quote_total'],'expectedAvailable':old['expected_available'],'expectedRevision':old['expected_revision']}
        st=c.execute('SELECT * FROM stock WHERE id=?',(req['stock_id'],)).fetchone()
        return {'request':rid,'owner':actor,'stock':req['stock_id'],'qty':req['qty'],'unitQuote':st['unit_quote'],'quoteTotal':st['unit_quote']*req['qty'],'expectedAvailable':st['available'],'expectedRevision':st['revision']}
def reserve_step(c,actor,key,oid,vals):
    o=c.execute('SELECT * FROM order_unit WHERE id=?',(oid,)).fetchone()
    if o['state']!='PENDING':raise Refusal('INVALID_STATE')
    if c.execute('UPDATE stock SET available=available-?,revision=revision+1 WHERE id=? AND available=? AND revision=? AND available>=?',(vals['qty'],vals['stock'],vals['expectedAvailable'],vals['expectedRevision'],vals['qty'])).rowcount!=1:raise Refusal('INVALID_STATE')
    c.execute('INSERT INTO reservation_receipt(order_unit_id,qty,quote_total) VALUES(?,?,?)',(oid,vals['qty'],vals['quoteTotal']))
    c.execute("UPDATE order_unit SET state='RESERVED' WHERE id=?",(oid,))
    c.execute('INSERT INTO audit(request_key,actor_id,target_id,resource,transition,before_state,after_state) VALUES(?,?,?,?,?,?,?)',(key,actor,oid,'OrderUnit','reserve','PENDING','RESERVED'))
def reserve_bundle(actor,key,vals,late=False):
    if actor!=3:raise Refusal('FORBIDDEN')
    reqbody={'quote':vals,'late':late}
    with transaction() as c:
        old=prior(c,actor,key,reqbody)
        if old:return old
        req=c.execute('SELECT * FROM request_unit WHERE id=?',(vals['request'],)).fetchone()
        st=c.execute('SELECT * FROM stock WHERE id=?',(vals['stock'],)).fetchone()
        if not req or not st or [req['owner_id'],req['stock_id'],req['qty'],st['unit_quote']]!=[vals['owner'],vals['stock'],vals['qty'],vals['unitQuote']]:raise Refusal('FORBIDDEN')
        if [st['available'],st['revision']]!=[vals['expectedAvailable'],vals['expectedRevision']]:raise Refusal('STALE')
        oid=c.execute("INSERT INTO order_unit(request_id,owner_id,stock_id,qty,unit_quote,quote_total,expected_available,expected_revision,state) VALUES(?,?,?,?,?,?,?,?,'PENDING')",(vals['request'],vals['owner'],vals['stock'],vals['qty'],vals['unitQuote'],vals['quoteTotal'],vals['expectedAvailable'],vals['expectedRevision'])).lastrowid
        reserve_step(c,actor,key,oid,vals)
        if late:reserve_step(c,actor,key,oid,vals)
        r={'ok':True,'id':oid}
        record(c,actor,key,reqbody,r)
        return r
# END mixed_policy_data
