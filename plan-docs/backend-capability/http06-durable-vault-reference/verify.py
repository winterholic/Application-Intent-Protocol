"""Executable independent controls over real SQLite files and spawned processes.
No token/key values printed, written to fixture source, or retained in artifacts.
"""
import json
import multiprocessing as mp
from dataclasses import replace
import os
from pathlib import Path
import secrets
import sqlite3
import stat
import tempfile
import time
from vault import Binding, VerifiedGrant, Vault, VaultError

C = mp.get_context('spawn')
checks = []


def check(label, condition):
    if not condition:
        print("FAIL", label, flush=True)
        raise AssertionError(label)
    checks.append(label)
    print("PASS", label, flush=True)


def rejection(fn):
    try:
        fn()
    except VaultError as e:
        # Strict code-only exception shape.
        if str(e) != e.code or e.args != (e.code,):
            return 'UNREDACTED'
        return e.code
    return 'ACCEPTED'


def token():
    return 'synthetic-' + secrets.token_urlsafe(48)


def grant(b, n=1000):
    return VerifiedGrant(b, token(), token(), n+1000, n+4000)


def binding(n):
    return Binding('fixture-session-'+n, 'fixture-issuer', 'fixture-client',
                   'fixture-subject-'+n, ('openid','profile'))


def open_vault(path,key,now,init=False,keyid='fixture-key-v1'):
    return Vault(Path(path),key,keyid,lambda:now,initialize=init)


def inspect(path, session):
    with sqlite3.connect(path) as c:
        c.row_factory=sqlite3.Row
        return dict(c.execute("SELECT * FROM vault WHERE session=?", (session,)).fetchone())


def raw_state(path):
    with sqlite3.connect(path) as c:
        return c.execute("SELECT * FROM vault ORDER BY session").fetchall()


def scan(path, forbidden):
    # DB and any extant rollback journal / WAL sidecars; not disk forensics.
    for p in Path(path).parent.iterdir():
        if p.is_file():
            raw=p.read_bytes()
            if any(f in raw for f in forbidden):
                return False
    return True


def await_msg(pipe,limit=10):
    if not pipe.poll(limit):
        raise AssertionError("spawned process did not report")
    return pipe.recv()


def wait_exit(process,limit=10):
    process.join(limit)
    if process.is_alive():
        process.terminate();process.join(3)
        raise AssertionError("spawned process hung")
    check("spawned process clean exit",process.exitcode==0)


def compete(path,key,b,old_refresh,newgrant,barrier,release,out):
    try:
        v=open_vault(path,key,1000)
        barrier.wait(8)
        try:
            lease=v.claim(b,200)
        except VaultError as e:
            out.send(('denied',e.code,os.getpid()))
            return
        out.send(('claimed',lease.version,lease.refresh_token==old_refresh,os.getpid()))
        if not release.wait(8):
            out.send(('unexpected','timeout'));return
        # Same winner process simulates trusted provider response (no provider call).
        v=open_vault(path,key,1010)
        code=rejection(lambda:v.settle(lease,newgrant))
        out.send(('settled',code,os.getpid()))
    except Exception:
        out.send(('unexpected','process'))
    finally:
        out.close()


def killed_after_claim(path,key,b,dispatch,out,wait):
    try:
        v=open_vault(path,key,1000)
        v.claim(b,200)
        with dispatch.get_lock():
            dispatch.value+=1
        # Simulated point where remote call might have spent a token, not an actual provider.
        out.send(('committed-lease-before-crash',os.getpid()))
        wait.wait(60)
    except Exception:
        out.send(('unexpected','process'))
    finally:
        out.close()


def attempt(path,key,b,now,out):
    try:
        v=open_vault(path,key,now)
        out.send(('claim',rejection(lambda:v.claim(b,100)),os.getpid()))
    except Exception:
        out.send(('unexpected','process'))
    finally:
        out.close()


def revoked_late_settle(path,key,b,newgrant,out,release):
    try:
        lease=open_vault(path,key,1000).claim(b,1000)
        out.send(('claimed',os.getpid()))
        if not release.wait(8):
            out.send(('unexpected','timeout'));return
        result=rejection(lambda:open_vault(path,key,1010).settle(lease,newgrant))
        out.send(('settled',result,os.getpid()))
    except Exception:
        out.send(('unexpected','process'))
    finally:
        out.close()


def blocked_settle(path,key,lease,newgrant,sharedclock,out,enter):
    try:
        # Constructor also takes a short write lock, so complete opening first.
        v=Vault(Path(path),key,'fixture-key-v1',lambda:sharedclock.value)
        out.send(('opened',os.getpid()))
        if not enter.wait(8):
            out.send(('unexpected','timeout'));return
        out.send(('settlement-attempt',os.getpid()))
        result=rejection(lambda:v.settle(lease,newgrant))
        out.send(('settled',result,os.getpid()))
    except Exception:
        out.send(('unexpected','process'))
    finally:
        out.close()


def serial_cases():
    with tempfile.TemporaryDirectory() as tmp:
        path=Path(tmp)/'vault.sqlite'
        key=os.urandom(32); a=binding('A');b=binding('B')
        v=open_vault(path,key,1000,True)
        ga,gb=grant(a),grant(b)
        v.link(ga);v.link(gb)
        forbidden=[key,ga.access_token.encode(),ga.refresh_token.encode(),gb.access_token.encode(),gb.refresh_token.encode()]
        check('private mode database',stat.S_IMODE(path.stat().st_mode)==0o600)
        check('two distinct linked rows',len(raw_state(path))==2)
        check('no plaintext tokens or key in DB/sidecars',scan(path,forbidden))
        check('restarted same key access A',open_vault(path,key,1001).access(a)==ga.access_token)
        check('restarted same key access B',open_vault(path,key,1001).access(b)==gb.access_token)
        check('wrong key same ID fails closed',rejection(lambda:open_vault(path,os.urandom(32),1001).access(a))=='STORE_INTEGRITY')
        check('wrong key id fails closed',rejection(lambda:open_vault(path,key,1001,keyid='other-key').access(a))=='STORE_INTEGRITY')
        baseline=raw_state(path)
        for label,foreign in [
                ('subject',replace(a,subject=b.subject)),('session',replace(a,session='unknown')),
                ('issuer',replace(a,issuer='other')),('client',replace(a,client='other')),
                ('scopes',replace(a,scopes=('openid',)))]:
            check('foreign '+label+' opaque',rejection(lambda:v.access(foreign))=='NOT_LINKED')
            check('foreign '+label+' no state change',raw_state(path)==baseline)
        check('occupied session cannot overwrite',rejection(lambda:v.link(grant(a)))=='SESSION_OCCUPIED')
        check('occupied foreign session cannot overwrite',rejection(lambda:v.link(grant(replace(a,subject=b.subject))))=='SESSION_OCCUPIED')
        check('existing link unchanged',raw_state(path)==baseline)
        lease=v.claim(a,200)
        encrypted=inspect(path,a.session); old_b=inspect(path,b.session)
        check('claim lease committed v2',encrypted['phase']=='LEASED' and encrypted['version']==2 and encrypted['deadline']==1200)
        check('lease metadata has fresh nonce',encrypted['nonce']!=baseline[0][-2])
        check('lease token repr redacted',ga.refresh_token not in repr(lease) and lease.lease_id not in repr(lease) and a.subject not in repr(lease))
        check('grant token repr redacted',ga.access_token not in repr(ga) and ga.refresh_token not in repr(ga) and a.subject not in repr(ga))
        check('access during pending refresh refused',rejection(lambda:v.access(a))=='REFRESH_BUSY')
        check('refresh contender refused',rejection(lambda:v.claim(a,200))=='REFRESH_BUSY')
        for l,forged in [('wrong id',replace(lease,lease_id='fake')),('wrong version',replace(lease,version=1)),
                         ('wrong old token',replace(lease,refresh_token=token())),('wrong deadline',replace(lease,deadline=1201))]:
            check(l+' stale settlement refused',rejection(lambda:v.settle(forged,grant(a)))=='STALE_LEASE')
            check(l+' unchanged',inspect(path,a.session)==encrypted)
        ga2=grant(a,1010); v2=open_vault(path,key,1010);v2.settle(lease,ga2)
        forbidden += [ga2.access_token.encode(),ga2.refresh_token.encode()]
        active=inspect(path,a.session)
        check('settle advances v3 and clears lease',active['phase']=='ACTIVE' and active['version']==3 and active['lease_id'] is None and active['deadline'] is None)
        check('settled nonce distinct',active['nonce']!=encrypted['nonce'])
        check('restarted reads rotated access',open_vault(path,key,1011).access(a)==ga2.access_token)
        check('other exact ciphertext row unchanged',inspect(path,b.session)==old_b)
        check('replayed settlement refused',rejection(lambda:v2.settle(lease,grant(a)))=='STALE_LEASE')
        check('stale settlement no mutation',inspect(path,a.session)==active)
        lease2=v2.claim(a,200)
        check('new lease holds rotated refresh',lease2.refresh_token==ga2.refresh_token and lease2.version==4)
        check('old lease while new lease held refused',rejection(lambda:v2.settle(lease,grant(a)))=='STALE_LEASE')
        check('new lease remains in force',inspect(path,a.session)['lease_id']==lease2.lease_id)
        v2.ambiguous(lease2)
        tomb=inspect(path,a.session)
        check('ambiguous result durable uncertainty and logical clear',tomb['phase']=='UNCERTAIN' and tomb['version']==5 and tomb['ciphertext'] is None and tomb['nonce'] is None)
        check('ambiguous restart cannot retry',rejection(lambda:open_vault(path,key,1020).claim(a,200))=='UNCERTAIN')
        check('ambiguous restart cannot read',rejection(lambda:open_vault(path,key,1020).access(a))=='UNCERTAIN')
        check('late success cannot revive uncertain row',rejection(lambda:v2.settle(lease2,ga2))=='STALE_LEASE')
        check('old session relink denied',rejection(lambda:v2.link(grant(a)))=='SESSION_OCCUPIED')
        # Revocation is local, not provider revocation.
        v2.revoke(a);v2.revoke(a)
        check('revocation idempotent tombstone',inspect(path,a.session)['phase']=='REVOKED' and inspect(path,a.session)['version']==6)
        check('revoked access denied after restart',rejection(lambda:open_vault(path,key,1020).access(a))=='REVOKED')
        check('revoked refresh denied after restart',rejection(lambda:open_vault(path,key,1020).claim(a,200))=='REVOKED')
        check('revoked relink denied',rejection(lambda:v2.link(grant(a)))=='SESSION_OCCUPIED')
        check('B ciphertext still unchanged',inspect(path,b.session)==old_b)
        check('access expiry does not return stale token',rejection(lambda:open_vault(path,key,2000).access(b))=='ACCESS_EXPIRED')
        check('access expiry still permits refresh',open_vault(path,key,2000).claim(b,100).refresh_token==gb.refresh_token)
        # At lease deadline, uncertainty wins over unsafe resend.
        check('expired lease durable uncertain refusal',rejection(lambda:open_vault(path,key,2100).claim(b,100))=='UNCERTAIN')
        check('expired lease ciphertext cleared',inspect(path,b.session)['ciphertext'] is None)
        check('no plaintext historical token/key in resulting files',scan(path,forbidden))
        z=binding('Z');gz=grant(z);v.link(gz)
        check('absolute refresh expiry local terminal',rejection(lambda:open_vault(path,key,5000).claim(z,100))=='EXPIRED')
        check('expired tokens logically cleared',inspect(path,z.session)['phase']=='EXPIRED' and inspect(path,z.session)['ciphertext'] is None)
        check('expired restart cannot revive',rejection(lambda:open_vault(path,key,5001).claim(z,100))=='EXPIRED')
        # Mismatch on returned trusted grant after possible dispatch cannot reuse old token.
        m=binding('M');gm=grant(m);v.link(gm);ml=v.claim(m,200)
        wrong=grant(replace(m,subject='different-subject'))
        check('provider grant binding mismatch fails uncertain',rejection(lambda:v.settle(ml,wrong))=='GRANT_REFUSED_UNCERTAIN' and inspect(path,m.session)['ciphertext'] is None)
        check('mismatched result no retry',rejection(lambda:v.claim(m,200))=='UNCERTAIN')
        n=binding('N');gn=grant(n);v.link(gn);nl=v.claim(n,200)
        check('scope drift after provider response fails uncertain',rejection(lambda:v.settle(nl,grant(replace(n,scopes=('openid',)))) )=='GRANT_REFUSED_UNCERTAIN')
        check('invalid lease TTL rejected',rejection(lambda:v.claim(n,0))=='BAD_LEASE_TTL')
        check('noncanonical scopes rejected',rejection(lambda:v.link(grant(replace(n,scopes=('profile','openid')))))=='BAD_BINDING')
        check('clock invalid rejected',rejection(lambda:open_vault(path,key,-1).access(n))=='BAD_CLOCK')
        check('key length rejected',rejection(lambda:open_vault(path,b'bad',1000))=='BAD_KEY')


def integrity_cases():
    with tempfile.TemporaryDirectory() as tmp:
        path=Path(tmp)/'vault.sqlite';key=os.urandom(32)
        v=open_vault(path,key,1000,True);a=binding('A');b=binding('B')
        ga,gb=grant(a),grant(b);v.link(ga);v.link(gb)
        ar,br=inspect(path,a.session),inspect(path,b.session)
        with sqlite3.connect(path) as c:
            c.execute("UPDATE vault SET nonce=?,ciphertext=? WHERE session=?",(br['nonce'],br['ciphertext'],a.session))
        check('cross-session ciphertext substitution rejected',rejection(lambda:v.access(a))=='STORE_INTEGRITY')
        check('other ciphertext not affected by tamper',v.access(b)==gb.access_token)
        with sqlite3.connect(path) as c:
            c.execute("UPDATE vault SET nonce=?,ciphertext=?,access_expires=access_expires+1 WHERE session=?",(ar['nonce'],ar['ciphertext'],a.session))
        check('expiry metadata tamper rejected',rejection(lambda:v.access(a))=='STORE_INTEGRITY')
        with sqlite3.connect(path) as c:
            c.execute("UPDATE vault SET access_expires=?,version=version+1 WHERE session=?",(ar['access_expires'],a.session))
        check('version metadata tamper rejected',rejection(lambda:v.claim(a,200))=='STORE_INTEGRITY')
        with sqlite3.connect(path) as c:
            c.execute("UPDATE vault SET version=? WHERE session=?",(ar['version'],a.session))
        lease=v.claim(a,200)
        with sqlite3.connect(path) as c:
            c.execute("UPDATE vault SET deadline=deadline+1 WHERE session=?",(a.session,))
        check('lease deadline tamper rejected',rejection(lambda:v.access(a))=='STORE_INTEGRITY')
        # Private-file controls, not a general hostile-filesystem claim.
        os.chmod(path,0o644)
        check('broader file mode rejected',rejection(lambda:open_vault(path,key,1000))=='PRIVATE_PATH_REQUIRED')
        os.chmod(path,0o600)
        symlink=Path(tmp)/'symlink.sqlite';symlink.symlink_to(path)
        check('symlink rejected',rejection(lambda:open_vault(symlink,key,1000))=='PRIVATE_PATH_REQUIRED')
        os.chmod(tmp,0o755)
        check('broader directory mode rejected',rejection(lambda:open_vault(path,key,1000))=='PRIVATE_PATH_REQUIRED')
        os.chmod(tmp,0o700)


def process_cases():
    with tempfile.TemporaryDirectory() as tmp:
        path=Path(tmp)/'vault.sqlite';key=os.urandom(32)
        a=binding('A');b=binding('B');g1,g2,gb=grant(a),grant(a,1010),grant(b)
        v=open_vault(path,key,1000,True);v.link(g1);v.link(gb);b_before=inspect(path,b.session)
        bar=C.Barrier(2);release=C.Event();ps=[];pipes=[]
        try:
            for _ in range(2):
                recv,send=C.Pipe(False)
                p=C.Process(target=compete,args=(str(path),key,a,g1.refresh_token,g2,bar,release,send))
                p.start();send.close();ps.append(p);pipes.append(recv)
            observations=[await_msg(i) for i in pipes]
            check('two distinct spawned workers',len({x[-1] for x in observations})==2)
            check('actual concurrent exactly one lease winner',sum(x[0]=='claimed' for x in observations)==1)
            check('loser rejected busy',sum(x[0]=='denied' and x[1]=='REFRESH_BUSY' for x in observations)==1)
            winner=next(i for i,x in enumerate(observations) if x[0]=='claimed')
            check('winner holds expected old refresh privately',observations[winner][1:3]==(2,True))
            check('independent persisted outstanding lease',inspect(path,a.session)['phase']=='LEASED' and inspect(path,a.session)['version']==2)
            check('old access refused from another process context',rejection(lambda:v.access(a))=='REFRESH_BUSY')
            release.set()
            result=await_msg(pipes[winner]);check('winner settles once',result[:2]==('settled','ACCEPTED'))
            for p in ps:wait_exit(p)
        finally:
            release.set()
            for p in ps:
                if p.is_alive():p.terminate();p.join(3)
            for r in pipes:r.close()
        check('post-multiprocess reopen rotated token',open_vault(path,key,1011).access(a)==g2.access_token)
        check('other user ciphertext unchanged after contention',inspect(path,b.session)==b_before)
        check('race final active version',inspect(path,a.session)['version']==3 and inspect(path,a.session)['phase']=='ACTIVE')
        # Crash in independently owned child after durable lease commit and simulated dispatch.
        x=binding('X');gx=grant(x);v.link(gx)
        count=C.Value('i',0);hold=C.Event();recv,send=C.Pipe(False)
        p=C.Process(target=killed_after_claim,args=(str(path),key,x,count,send,hold))
        p.start();send.close()
        try:
            outcome=await_msg(recv);check('crash worker confirms durable lease before termination',outcome[0]=='committed-lease-before-crash' and inspect(path,x.session)['phase']=='LEASED')
            check('simulated dispatch marked once',count.value==1)
            p.terminate();p.join(5);check('actual child process terminated',p.exitcode is not None and p.exitcode<0)
        finally:
            if p.is_alive():p.kill();p.join(3)
            recv.close()
        for t,want in [(1100,'REFRESH_BUSY'),(1200,'UNCERTAIN'),(1201,'UNCERTAIN')]:
            recv,send=C.Pipe(False);p=C.Process(target=attempt,args=(str(path),key,x,t,send));p.start();send.close()
            try:
                outcome=await_msg(recv)
                check('post-crash restarted attempt '+str(t)+' fails closed',outcome[:2]==('claim',want))
                wait_exit(p)
            finally:
                if p.is_alive():p.terminate();p.join(3)
                recv.close()
        check('crash never dispatches again',count.value==1)
        check('crash recovery durable uncertain cleared',inspect(path,x.session)['phase']=='UNCERTAIN' and inspect(path,x.session)['ciphertext'] is None)
        # Revocation race: another live process owns lease; local revoke before delayed success.
        y=binding('Y');gy,gy2=grant(y),grant(y,1010);v.link(gy);release=C.Event();recv,send=C.Pipe(False)
        p=C.Process(target=revoked_late_settle,args=(str(path),key,y,gy2,send,release));p.start();send.close()
        try:
            check('revocation race worker holds lease',await_msg(recv)[0]=='claimed')
            v.revoke(y);revoked=inspect(path,y.session)
            check('local revocation commits before worker returns',revoked['phase']=='REVOKED' and revoked['ciphertext'] is None)
            release.set();check('late remote result fenced after revoke',await_msg(recv)[:2]==('settled','STALE_LEASE'))
            wait_exit(p)
            check('late result does not mutate revoked row',inspect(path,y.session)==revoked)
        finally:
            release.set()
            if p.is_alive():p.terminate();p.join(3)
            recv.close()
        # Check deadline measured after real SQLite write-lock wait, not pre-lock.
        q=binding('Q');gq,gq2=grant(q),grant(q,1010);v.link(gq);lease=v.claim(q,200)
        sharedclock=C.Value('q',1100);enter=C.Event();recv,send=C.Pipe(False)
        p=C.Process(target=blocked_settle,args=(str(path),key,lease,gq2,sharedclock,send,enter));p.start();send.close()
        try:
            check('lock-delay worker opened',await_msg(recv)[0]=='opened')
            with sqlite3.connect(path,isolation_level=None) as guard:
                guard.execute('BEGIN IMMEDIATE')
                enter.set();check('settlement started while independent DB lock held',await_msg(recv)[0]=='settlement-attempt')
                time.sleep(0.1)
                sharedclock.value=1200
                guard.execute('COMMIT')
            check('elapsed lease refused after lock acquisition',await_msg(recv)[:2]==('settled','UNCERTAIN'))
            wait_exit(p)
            check('expired late settlement logical clear',inspect(path,q.session)['phase']=='UNCERTAIN' and inspect(path,q.session)['ciphertext'] is None)
        finally:
            enter.set()
            if p.is_alive():p.terminate();p.join(3)
            recv.close()
        check('no process-history token/key plaintext in files',scan(path,[key]+[t.encode() for g in (g1,g2,gb,gx,gy,gy2,gq,gq2) for t in (g.access_token,g.refresh_token)]))


if __name__ == '__main__':
    serial_cases();integrity_cases();process_cases()
    print('SUMMARY',len(checks),'/',len(checks),flush=True)
    Path('checks.json').write_text(json.dumps({'checks':checks,'count':len(checks)},indent=2))
