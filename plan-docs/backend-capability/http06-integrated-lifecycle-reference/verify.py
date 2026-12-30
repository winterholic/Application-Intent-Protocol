"""Actual local integrated lifecycle, exact pinned modules, synthetic oracle only."""
import hashlib,json,multiprocessing as mp,os,sqlite3,sys,tempfile,time
from dataclasses import replace
from pathlib import Path

HERE=Path(__file__).resolve().parent
# Reuse exact copies in evidence archive. Repo-native sibling imports allowed
# only after pin verification (for a docs-only integration without duplication).
for directory,filename,digest in [
    ('http06-durable-vault-reference','vault.py','a79b16bfe428f103164c2abdca4b786a730bf944befbcd1043a20a10f3991697'),
    ('http06-durable-callback-state-reference','callback_state.py','1f64398b8dfdf77f57ef5f62667367c20aaeec29a7da8db0bd5199b7b5a8463b')]:
    path=HERE/'pinned'/filename
    if not path.exists():path=HERE.parent/directory/filename
    if hashlib.sha256(path.read_bytes()).hexdigest()!=digest:raise AssertionError('dependency pin mismatch')
    sys.path.insert(0,str(path.parent))

from fixture import Flow,FixtureError,digest
from callback_state import CallbackError,s256
from vault import VaultError

C=mp.get_context('spawn');checks=[]
def ok(label,test):
    if not test:raise AssertionError(label)
    checks.append(label);print('PASS',label,flush=True)

def reject(fn):
    try:fn()
    except (CallbackError,VaultError,FixtureError) as e:
        return e.code if str(e)==e.code and e.args==(e.code,) else 'UNREDACTED'
    return 'ACCEPTED'

def db_one(d,name,sql,args):
    with sqlite3.connect(Path(d)/name) as c:
        c.row_factory=sqlite3.Row
        r=c.execute(sql,args).fetchone()
        return None if r is None else dict(r)

def state(d,start):
    return db_one(d,'callback.sqlite','SELECT * FROM callback_state WHERE state_hash=?',(digest(start.state),))

def grant(d,b):
    return db_one(d,'oracle.sqlite','SELECT * FROM grants WHERE session=?',(b.session,))

def code_row(d,start):
    return db_one(d,'oracle.sqlite','SELECT * FROM codes WHERE code_hash=?',(digest(start.code),))

def vaultrow(d,b):
    return db_one(d,'vault.sqlite','SELECT * FROM vault WHERE session=?',(b.session,))

def peer(d,b):
    return (grant(d,b),vaultrow(d,b))

def scan(d,values):
    return not any(v in f.read_bytes() for f in Path(d).iterdir() if f.is_file() for v in values)

def secrets_for(keys,start,intent=None,g=None):
    values=list(keys)+[start.state.encode(),start.code.encode()]
    if intent is not None:values.append(intent.verifier.encode())
    if g is not None:values.extend((g.access_token.encode(),g.refresh_token.encode()))
    return values

def recv(r):
    if not r.poll(10):raise AssertionError('child timeout')
    return r.recv()

def clean(p,r):
    if p.is_alive():p.terminate();p.join(3)
    r.close()

def finish(p):
    p.join(8)
    if p.is_alive():p.terminate();p.join(3);raise AssertionError('child hung')
    ok('actual child exited successfully',p.exitcode==0)

def callback_worker(d,keys,b,start,where,barrier,hold,out):
    try:
        f=Flow(d,*keys,1000)
        if barrier is not None:barrier.wait(8)
        try:intent=f.consume(b,start.callback)
        except (CallbackError,VaultError,FixtureError) as e:
            out.send(('denied',e.code,os.getpid()));return
        if where=='consume-before-exchange':
            out.send(('consume-committed',s256(intent.verifier)==start.challenge,scan(d,secrets_for(keys,start,intent)),os.getpid()))
            hold.wait(60);return
        try:g=f.exchange(intent)
        except (CallbackError,VaultError,FixtureError) as e:
            out.send(('denied-exchange',e.code,os.getpid()));return
        if where=='grant-before-link':
            out.send(('grant-committed',g.binding==f.config.vault_binding(b),scan(d,secrets_for(keys,start,intent,g)),os.getpid()))
            hold.wait(60);return
        f.link(b,g)
        # No token/code/verifier in IPC output, only booleans and process ID.
        safe=scan(d,secrets_for(keys,start,intent,g))
        access=f.vault.access(g.binding)
        valid=f.oracle.access_valid(g.binding,access) and access==g.access_token
        if where=='link-before-ack':
            out.send(('link-committed-test-marker',valid,safe,os.getpid()))
            hold.wait(60);return
        out.send(('ack',valid,safe,os.getpid()))
    except Exception:out.send(('unexpected',))
    finally:out.close()

def refresh_revoke_worker(d,keys,b,where,out):
    try:
        f=Flow(d,*keys,1010 if where=='refresh' else 1020)
        vb=f.config.vault_binding(b);old_access=f.vault.access(vb)
        if where=='refresh':
            # Exercise integrated sequence across both stores and oracle.
            lease=f.vault.claim(vb,200)
            g=f.oracle.refresh(lease);f.vault.settle(lease,g)
            valid=(g.binding==vb and f.vault.access(vb)==g.access_token and
                   not f.oracle.access_valid(vb,old_access) and f.oracle.access_valid(vb,g.access_token))
            stale=reject(lambda:f.oracle.refresh(lease))
            safe=scan(d,list(keys)+[old_access.encode(),lease.refresh_token.encode(),g.access_token.encode(),g.refresh_token.encode()])
            out.send(('refreshed',valid,stale,safe,os.getpid()))
        else:
            f.revoke(b)
            out.send(('revoked',reject(lambda:f.vault.access(vb)),not f.oracle.access_valid(vb,old_access),
                      scan(d,list(keys)+[old_access.encode()]),os.getpid()))
    except Exception:out.send(('unexpected',))
    finally:out.close()

def launch(d,keys,b,start,where='normal',barrier=None,hold=None):
    r,s=C.Pipe(False);p=C.Process(target=callback_worker,args=(str(d),keys,b,start,where,barrier,hold,s))
    p.start();s.close();return p,r

def life(d,keys,b,where):
    r,s=C.Pipe(False);p=C.Process(target=refresh_revoke_worker,args=(str(d),keys,b,where,s));p.start();s.close()
    try:
        m=recv(r);finish(p);return m
    finally:clean(p,r)

def normal_and_crashes():
    with tempfile.TemporaryDirectory() as tmp:
        d=Path(tmp);keys=(os.urandom(32),os.urandom(32));f=Flow(d,*keys,1000,True)
        def ident(n):return f.config.callback_binding('fixture-session-'+n,'fixture-subject-'+n)
        a,b=ident('A'),ident('B');sa,sb=f.begin(a),f.begin(b)
        forbidden=list(keys)+[x.encode() for s in (sa,sb) for x in (s.state,s.code)]
        ok('pinned dependencies exact verified',True)
        ok('callback and vault keys independent',keys[0]!=keys[1])
        ok('distinct starts exact known issuer/client/redirect and subjects',a.subject!=b.subject and a.issuer==b.issuer and a.client==b.client and a.redirect==b.redirect)
        ok('provider-model code digests only unused',code_row(d,sa)['used']==code_row(d,sb)['used']==0)
        ok('no start state/code/key plaintext',scan(d,forbidden))
        before=state(d,sa)
        # A third trusted synthetic identity attempts A's callback; rejected
        # before the strict local exchange oracle, exact source rows unchanged.
        p,r=launch(d,keys,b,sa)
        try:ok('cross-user callback stops before oracle',recv(r)[:2]==('denied','STATE_INVALID'));finish(p)
        finally:clean(p,r)
        ok('foreign callback leaves A state and code unused',state(d,sa)==before and code_row(d,sa)['used']==0 and grant(d,a) is None)
        # Two actual processes contend for one callback; only one provider-model
        # exchange and one durable link can happen.
        barrier=C.Barrier(2);workers=[]
        try:
            for _ in range(2):workers.append(launch(d,keys,a,sa,barrier=barrier))
            answers=[recv(r) for _,r in workers]
            ok('two actual callback worker PIDs',len({m[-1] for m in answers})==2)
            ok('one callback→oracle→vault acknowledgment',sum(m[0]=='ack' for m in answers)==1)
            ok('one loser refused before oracle',sum(m[:2]==('denied','STATE_INVALID') for m in answers)==1)
            win=next(m for m in answers if m[0]=='ack')
            ok('winner token verified by strict synthetic oracle and no plaintext',win[1:3]==(True,True))
            for p,r in workers:finish(p)
        finally:
            for p,r in workers:clean(p,r)
        ok('callback consumed and encrypted verifier cleared',state(d,sa)['phase']=='CONSUMED' and state(d,sa)['ciphertext'] is None)
        g=grant(d,a);v=vaultrow(d,a)
        ok('oracle code spent exactly one fixture exchange',code_row(d,sa)['used']==1 and g['exchanges']==1 and g['generation']==1)
        ok('durable encrypted vault linked once v1',v['phase']=='ACTIVE' and v['version']==1 and v['ciphertext'] is not None)
        fa=Flow(d,*keys,1001);va=fa.config.vault_binding(a)
        ok('restart verifies access and fixed scope',fa.oracle.access_valid(va,fa.vault.access(va)) and va.scopes==('openid','profile'))
        ok('scope substitution fails vault binding',reject(lambda:fa.vault.access(replace(va,scopes=('openid',))))=='NOT_LINKED')
        old_access=fa.vault.access(va);forbidden.append(old_access.encode())
        # Link B independently, then check exact B rows through A's lifecycle.
        p,r=launch(d,keys,b,sb)
        try:ok('B separate session linked and verified',recv(r)[:3]==('ack',True,True));finish(p)
        finally:clean(p,r)
        bbefore=peer(d,b)
        ok('B separate code exchange exactly one',grant(d,b)['exchanges']==1)
        result=life(d,keys,a,'refresh')
        ok('separate process refresh rotates oracle/vault',result[:4]==('refreshed',True,'FIXTURE_INVALID_GRANT',True))
        vg,gg=peer(d,a)[1],peer(d,a)[0]
        ok('vault active v3 and oracle generation2',vg['phase']=='ACTIVE' and vg['version']==3 and gg['generation']==2 and gg['refreshes']==1 and gg['exchanges']==1)
        ok('B exact provider and ciphertext rows unchanged through A refresh',peer(d,b)==bbefore)
        fresh=Flow(d,*keys,1011).vault.access(va);forbidden.append(fresh.encode())
        ok('restart sees new token and no stale oracle token validity',fresh!=old_access and not fa.oracle.access_valid(va,old_access) and fa.oracle.access_valid(va,fresh))
        result=life(d,keys,a,'revoke')
        ok('independent worker local revoke and fixture account revoke',result[:4]==('revoked','REVOKED',True,True))
        vg,gg=peer(d,a)[1],peer(d,a)[0]
        ok('local ciphertext cleared, oracle digests revoked',vg['phase']=='REVOKED' and vg['version']==4 and vg['ciphertext'] is None and gg['revoked']==1 and gg['revocations']==1 and gg['refresh_hash'] is None and gg['access_hash'] is None)
        ok('B exact rows unchanged through A revoke',peer(d,b)==bbefore)
        ok('A local access denied after another restart',reject(lambda:Flow(d,*keys,1021).vault.access(va))=='REVOKED')
        # Wrong code from a different fixture grant context: callback consume
        # can succeed, strict local provider oracle rejects, no linked session.
        c,e=ident('C'),ident('E');sc,se=f.begin(c),f.begin(e)
        from urllib.parse import urlencode
        wrong=replace(sc,callback=c.redirect+'?'+urlencode({'state':sc.state,'code':se.code}))
        # Start replaces callback only; code is not logged.
        p,r=launch(d,keys,c,wrong)
        try:ok('cross-binding code refused by strict oracle after consume',recv(r)[:2]==('denied-exchange','FIXTURE_INVALID_GRANT'));finish(p)
        finally:clean(p,r)
        ok('oracle mismatch creates no local or provider grant',grant(d,c) is None and vaultrow(d,c) is None and code_row(d,se)['used']==0 and code_row(d,sc)['used']==0)
        ok('oracle mismatch leaves consumed state, refuses guessed retry',state(d,sc)['phase']=='CONSUMED' and reject(lambda:Flow(d,*keys,1001).finish(c,sc.callback))=='STATE_INVALID')
        ok('unrelated code state not consumed',state(d,se)['phase']=='PENDING')
        # Crash three distinct integration seams; durable test marker differs
        # from application acknowledgment. Restart never reruns exchange.
        for where,expected in [('consume-before-exchange','consume-committed'),
                               ('grant-before-link','grant-committed'),
                               ('link-before-ack','link-committed-test-marker')]:
            cb=ident(where);s=f.begin(cb);forbidden.extend([s.state.encode(),s.code.encode()]);hold=C.Event()
            p,r=launch(d,keys,cb,s,where=where,hold=hold)
            try:
                m=recv(r);ok(where+' durable marker valid and no plaintext',m[:3]==(expected,True,True))
                ok(where+' consumed row committed prior to process kill',state(d,s)['phase']=='CONSUMED' and state(d,s)['ciphertext'] is None)
                p.terminate();p.join(5);ok(where+' actual child process terminated before ack',p.exitcode is not None and p.exitcode<0)
            finally:clean(p,r)
            before=(state(d,s),code_row(d,s),grant(d,cb),vaultrow(d,cb))
            # A restarted process attempts exactly the earlier callback; it
            # must never spend the code or synthesize a success response.
            p,r=launch(d,keys,cb,s)
            try:ok(where+' restarted callback fails closed before exchange',recv(r)[:2]==('denied','STATE_INVALID'));finish(p)
            finally:clean(p,r)
            after=(state(d,s),code_row(d,s),grant(d,cb),vaultrow(d,cb))
            ok(where+' all state/code/oracle/vault rows byte-identical after retry',after==before)
            restarted=Flow(d,*keys,1001);vb=restarted.config.vault_binding(cb)
            if where=='consume-before-exchange':
                ok(where+' code unspent, no issued grant, no vault row',after[1]['used']==0 and after[2] is None and after[3] is None)
                ok(where+' no guessed local link',reject(lambda:restarted.vault.access(vb))=='NOT_LINKED')
            elif where=='grant-before-link':
                ok(where+' exact one spent fixture grant but no local link',after[1]['used']==1 and after[2]['exchanges']==1 and after[3] is None)
                ok(where+' no guessed local link after ambiguous exchange',reject(lambda:restarted.vault.access(vb))=='NOT_LINKED')
            else:
                ok(where+' exact one exchange and committed active vault row',after[1]['used']==1 and after[2]['exchanges']==1 and after[3]['phase']=='ACTIVE' and after[3]['version']==1)
                observed=restarted.vault.access(vb)
                ok(where+' independent trusted status observes valid linked token, not callback ack',restarted.oracle.access_valid(vb,observed))
                forbidden.append(observed.encode())
        ok('B exact rows unchanged through all ambiguity tests',peer(d,b)==bbefore)
        ok('provider model/app DBs no raw state/code/key/access on final scan',scan(d,forbidden))
        # No DB/files or credentials leave the ephemeral test directory.
if __name__=='__main__':
    normal_and_crashes()
    print('SUMMARY',len(checks),'/',len(checks),flush=True)
    Path('checks.json').write_text(json.dumps({'checks':checks,'count':len(checks)},indent=2))
