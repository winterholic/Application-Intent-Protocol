"""Recovery fixture: same pinned callback_state.py, new compact test harness.
Synthetic only, no values logged or retained. Actual local SQLite/process tests.
"""
import base64,hashlib,json,multiprocessing as mp,os,secrets,sqlite3,stat,tempfile,time
from dataclasses import replace
from pathlib import Path
from urllib.parse import urlencode
from callback_state import CallbackBinding,CallbackStore,CallbackError,s256
C=mp.get_context('spawn');checks=[]
def ok(label,test):
    if not test:raise AssertionError(label)
    checks.append(label);print('PASS',label,flush=True)
def reject(fn):
    try:fn()
    except CallbackError as e:return e.code if str(e)==e.code and e.args==(e.code,) else 'UNREDACTED'
    return 'ACCEPTED'
def bind(n):
    return CallbackBinding('fixture-session-'+n,'https://issuer.invalid/realm','fixture-client','https://app.invalid/oauth/callback','fixture-subject-'+n)
def store(path,key,t,init=False,kid='key1'):
    return CallbackStore(Path(path),key,kid,lambda:t,initialize=init)
def code():return 'fixture-code-'+secrets.token_urlsafe(32)
def url(b,state,c):return b.redirect+'?'+urlencode({'state':state,'code':c})
def digest(s):return hashlib.sha256(s.encode('ascii')).digest()
def challenge(v):return base64.urlsafe_b64encode(digest(v)).rstrip(b'=').decode('ascii')
def row(p,s):
    with sqlite3.connect(p) as c:
        c.row_factory=sqlite3.Row
        return dict(c.execute('SELECT * FROM callback_state WHERE state_hash=?',(digest(s),)).fetchone())
def allrows(p):
    with sqlite3.connect(p) as c:return c.execute('SELECT * FROM callback_state ORDER BY state_hash').fetchall()
def files(p):return [q.read_bytes() for q in Path(p).parent.iterdir() if q.is_file()]
def absent(bufs,values):return not any(v in f for v in values for f in bufs)
def msg(pipe):
    if not pipe.poll(8):raise AssertionError('child timeout')
    return pipe.recv()
def finish(p):
    p.join(8)
    if p.is_alive():p.terminate();p.join(3);raise AssertionError('child hung')
    ok('actual child clean exit',p.exitcode==0)
def run_child(path,key,b,urlstr,t,expected_challenge,expected_code,barrier,dispatch,out,hold=None,after=False,clock=None,enter=None):
    try:
        st=store(path,key,t) if clock is None else CallbackStore(Path(path),key,'key1',lambda:clock.value)
        if enter is not None:
            out.send(('opened',os.getpid()))
            if not enter.wait(8):out.send(('timeout',));return
            out.send(('attempt',os.getpid()))
        if barrier is not None:barrier.wait(8)
        try:intent=st.consume(b,urlstr)
        except CallbackError as e:out.send(('denied',e.code,os.getpid()));return
        if hold is None or after:
            with dispatch.get_lock():dispatch.value+=1
        out.send(('accepted',challenge(intent.verifier)==expected_challenge,intent.code==expected_code,intent.binding==b,os.getpid()))
        if hold is not None:hold.wait(60)
    except Exception:out.send(('unexpected',))
    finally:out.close()
def launch(*args,**kwargs):
    recv,send=C.Pipe(False)
    p=C.Process(target=run_child,args=(*args,send),kwargs=kwargs);p.start();send.close()
    return p,recv
def cleanup(p,r):
    if p.is_alive():p.terminate();p.join(3)
    r.close()
def sequential():
    ok('RFC7636 public known vector',s256('dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk')=='E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM')
    with tempfile.TemporaryDirectory() as tmp:
        p=Path(tmp)/'state.sqlite';key=os.urandom(32);a,b=bind('A'),bind('B')
        st=store(p,key,1000,True);sa,sa2,sb=st.begin(a,200),st.begin(a,200),st.begin(b,200)
        ca,cb=code(),code();callback=url(a,sa.state,ca);unknown=secrets.token_urlsafe(32)
        ar,a2r,br=[row(p,s.state) for s in (sa,sa2,sb)]
        ok('private DB file',stat.S_IMODE(p.stat().st_mode)==0o600)
        ok('distinct state challenge and nonce',len({sa.state,sa2.state,sb.state})==len({sa.challenge,sa2.challenge,sb.challenge})==len({r['nonce'] for r in (ar,a2r,br)})==3)
        ok('three independent starts persisted',len(allrows(p))==3 and ar['state_hash']==digest(sa.state))
        ok('no verifier exposed in begin',set(vars(sa))=={'state','challenge','expires','method'})
        ok('public start method and exact expiry',sa.method=='S256' and sa.expires==1200)
        ok('start repr secret redaction',sa.state not in repr(sa) and sa.challenge not in repr(sa))
        pending=files(p);forbidden=[key]+[x.encode() for x in (sa.state,sa2.state,sb.state,ca,cb,unknown)]
        ok('state code key absent in pending DB',absent(pending,forbidden))
        before=allrows(p)
        variants=[
            ('unknown state',a,url(a,unknown,ca),'STATE_INVALID'),
            ('wrong session',replace(a,session=b.session),callback,'STATE_INVALID'),
            ('wrong subject',replace(a,subject=b.subject),callback,'STATE_INVALID'),
            ('wrong issuer',replace(a,issuer='https://other.invalid/realm'),callback,'STATE_INVALID'),
            ('wrong client',replace(a,client='other'),callback,'STATE_INVALID'),
            ('wrong bound redirect',replace(a,redirect='https://app.invalid/other'),url(replace(a,redirect='https://app.invalid/other'),sa.state,ca),'STATE_INVALID'),
            ('other real synthetic user',b,callback,'STATE_INVALID'),
            ('redirect host',a,callback.replace('app.invalid','else.invalid'),'CALLBACK_URI'),
            ('redirect path',a,callback.replace('/oauth/callback','/oauth/callback-more'),'CALLBACK_URI'),
            ('userinfo',a,callback.replace('app.invalid','app.invalid@else.invalid'),'CALLBACK_URI'),
            ('redirect case exact',a,callback.replace('app.invalid','APP.invalid'),'CALLBACK_URI'),
            ('fragment',a,callback+'#frag','BAD_CALLBACK'),
            ('duplicate state',a,callback+'&state='+sa.state,'BAD_CALLBACK'),
            ('duplicate code',a,callback+'&code='+ca,'BAD_CALLBACK'),
            ('extra parameter',a,callback+'&other=x','BAD_CALLBACK'),
            ('missing code',a,a.redirect+'?state='+sa.state,'BAD_CALLBACK'),
            ('blank code',a,a.redirect+'?state='+sa.state+'&code=','BAD_CALLBACK'),
            ('missing state',a,a.redirect+'?code='+ca,'BAD_CALLBACK'),
            ('bad percent',a,a.redirect+'?state='+sa.state+'&code=%GG','BAD_CALLBACK'),
            ('bad UTF8',a,a.redirect+'?state='+sa.state+'&code=%FF','BAD_CALLBACK'),
            ('short state',a,a.redirect+'?state=short&code='+ca,'STATE_INVALID'),
            ('raw newline',a,callback+'\n','BAD_CALLBACK'),
            ('encoded NUL',a,a.redirect+'?state='+sa.state+'&code=%00','BAD_CALLBACK'),
            ('too long code',a,a.redirect+'?state='+sa.state+'&code='+'x'*2049,'BAD_CALLBACK')]
        for label,bi,u,want in variants:
            ok(label+' code-only denial',reject(lambda:st.consume(bi,u))==want)
            ok(label+' exact unchanged',allrows(p)==before)
        ok('wrong key closed',reject(lambda:store(p,os.urandom(32),1001).consume(a,callback))=='STORE_INTEGRITY')
        ok('wrong key ID closed',reject(lambda:store(p,key,1001,kid='wrong').consume(a,callback))=='STORE_INTEGRITY')
        ok('wrong keys leave exact pending',allrows(p)==before)
        intent=store(p,key,1001).consume(a,callback)
        ok('restart recovers exact verifier challenge',challenge(intent.verifier)==sa.challenge and 43<=len(intent.verifier)<=128)
        ok('exact bound exchange intent',intent.code==ca and intent.binding==a)
        ok('intent repr secrets redacted',all(x not in repr(intent) for x in (ca,intent.verifier,a.session)))
        forbidden.append(intent.verifier.encode())
        ok('pending DB snapshot no verifier plaintext',absent(pending,forbidden))
        terminal=row(p,sa.state)
        ok('consumed v2 ciphertext cleared',terminal['phase']=='CONSUMED' and terminal['version']==2 and terminal['ciphertext'] is None and terminal['nonce'] is None)
        for c in (ca,code()):
            ok('replayed state denied after restart',reject(lambda:store(p,key,1002).consume(a,url(a,sa.state,c)))=='STATE_INVALID')
            ok('terminal state byte-exact unchanged',row(p,sa.state)==terminal)
        ok('separate flows exact ciphertext unchanged',row(p,sa2.state)==a2r and row(p,sb.state)==br)
        bi=store(p,key,1002).consume(b,url(b,sb.state,cb));forbidden.append(bi.verifier.encode())
        ok('separate user verifier challenge isolated',bi.binding==b and bi.code==cb and bi.verifier!=intent.verifier and challenge(bi.verifier)==sb.challenge)
        ok('exact deadline denied before consume',reject(lambda:store(p,key,1200).consume(a,url(a,sa2.state,code())))=='STATE_EXPIRED')
        expired=row(p,sa2.state)
        ok('expired v2 verifier cleared',expired['phase']=='EXPIRED' and expired['version']==2 and expired['ciphertext'] is None)
        ok('expired state replay opaque',reject(lambda:store(p,key,1201).consume(a,url(a,sa2.state,code())))=='STATE_INVALID')
        ok('expired tombstone unchanged',row(p,sa2.state)==expired)
        ok('all terminal files no plaintext',absent(files(p),forbidden))
        for label,fn,want in [
            ('bad TTL',lambda:st.begin(a,0),'BAD_TTL'),('oversize TTL',lambda:st.begin(a,300001),'BAD_TTL'),
            ('bad clock',lambda:store(p,key,-1).begin(a),'BAD_CLOCK'),
            ('nonHTTPS redirect',lambda:st.begin(replace(a,redirect='http://app.invalid/cb')),'BAD_BINDING'),
            ('redirect fixed query unsupported',lambda:st.begin(replace(a,redirect='https://app.invalid/cb?fixed=x')),'BAD_BINDING'),
            ('unknown subject unsupported',lambda:st.begin(replace(a,subject='')),'BAD_BINDING'),
            ('bad key',lambda:store(p,b'bad',1000),'BAD_KEY')]:
            ok(label,reject(fn)==want)
def integrity():
    with tempfile.TemporaryDirectory() as tmp:
        p=Path(tmp)/'state.sqlite';key=os.urandom(32);a,b=bind('A'),bind('B');st=store(p,key,1000,True)
        sa,sb=st.begin(a,200),st.begin(b,200);ar,br=row(p,sa.state),row(p,sb.state);u=url(a,sa.state,code())
        def update(sql,args):
            with sqlite3.connect(p) as c:c.execute(sql,args)
        update('UPDATE callback_state SET nonce=?,ciphertext=? WHERE state_hash=?',(br['nonce'],br['ciphertext'],digest(sa.state)))
        ok('transplanted ciphertext fails integrity',reject(lambda:st.consume(a,u))=='STORE_INTEGRITY')
        ok('transplant leaves target pending and peer unchanged',row(p,sa.state)['phase']=='PENDING' and row(p,sb.state)==br)
        update('UPDATE callback_state SET nonce=?,ciphertext=?,expires=expires+1 WHERE state_hash=?',(ar['nonce'],ar['ciphertext'],digest(sa.state)))
        ok('tampered expiry integrity failure',reject(lambda:st.consume(a,u))=='STORE_INTEGRITY')
        update('UPDATE callback_state SET expires=?,version=version+1 WHERE state_hash=?',(ar['expires'],digest(sa.state)))
        ok('tampered version integrity failure',reject(lambda:st.consume(a,u))=='STORE_INTEGRITY')
        update('UPDATE callback_state SET version=?,challenge=? WHERE state_hash=?',(ar['version'],sb.challenge,digest(sa.state)))
        ok('tampered challenge integrity failure',reject(lambda:st.consume(a,u))=='STORE_INTEGRITY')
        update('UPDATE callback_state SET challenge=?,issuer=? WHERE state_hash=?',(ar['challenge'],'https://other.invalid/realm',digest(sa.state)))
        ok('tampered issuer despite forged matching binding integrity failure',reject(lambda:st.consume(replace(a,issuer='https://other.invalid/realm'),u))=='STORE_INTEGRITY')
        ok('integrity failures never consume',row(p,sa.state)['phase']=='PENDING')
        os.chmod(p,0o644);ok('broader DB mode denied',reject(lambda:store(p,key,1001))=='PRIVATE_PATH_REQUIRED');os.chmod(p,0o600)
        symlink=Path(tmp)/'link.sqlite';symlink.symlink_to(p)
        ok('symlink denied',reject(lambda:store(symlink,key,1001))=='PRIVATE_PATH_REQUIRED')
        os.chmod(tmp,0o755);ok('broader directory denied',reject(lambda:store(p,key,1001))=='PRIVATE_PATH_REQUIRED');os.chmod(tmp,0o700)
def processes():
    with tempfile.TemporaryDirectory() as tmp:
        p=Path(tmp)/'state.sqlite';key=os.urandom(32);a,b=bind('A'),bind('B');st=store(p,key,1000,True)
        sa,sb=st.begin(a,200),st.begin(b,200);ca=code();u=url(a,sa.state,ca);br=row(p,sb.state)
        dispatch=C.Value('i',0);bar=C.Barrier(2);workers=[]
        try:
            for i in range(2):workers.append(launch(str(p),key,a,u,1000,sa.challenge,ca,bar,dispatch))
            answers=[msg(r) for _,r in workers]
            ok('two actual distinct spawned processes',len({x[-1] for x in answers})==2)
            ok('one callback CAS winner',sum(x[0]=='accepted' for x in answers)==1)
            ok('other callback refused before simulated dispatch',sum(x[:2]==('denied','STATE_INVALID') for x in answers)==1)
            ok('winner exact private intent',next(x for x in answers if x[0]=='accepted')[1:4]==(True,True,True))
            for proc,r in workers:finish(proc)
        finally:
            for proc,r in workers:cleanup(proc,r)
        ok('exact one synthetic dispatch',dispatch.value==1)
        ok('persistent consumed and no ciphertext',row(p,sa.state)['phase']=='CONSUMED' and row(p,sa.state)['ciphertext'] is None)
        ok('other user exact pending after process race',row(p,sb.state)==br)
        ok('parent restart replay refused',reject(lambda:store(p,key,1001).consume(a,u))=='STATE_INVALID')
        forbidden=[key,sa.state.encode(),sb.state.encode(),ca.encode()]
        for after in (False,True):
            name='after dispatch' if after else 'before dispatch';s=st.begin(a,200);cc=code();call=url(a,s.state,cc);forbidden.extend([s.state.encode(),cc.encode()])
            counter=C.Value('i',0);hold=C.Event();proc,r=launch(str(p),key,a,call,1000,s.challenge,cc,None,counter,hold=hold,after=after)
            try:
                ok(name+' actual child committed consume',msg(r)[:4]==('accepted',True,True,True))
                ok(name+' persisted terminal before kill',row(p,s.state)['phase']=='CONSUMED' and row(p,s.state)['ciphertext'] is None)
                ok(name+' dispatch marker matches boundary',counter.value==int(after))
                proc.terminate();proc.join(5);ok(name+' real process terminated',proc.exitcode is not None and proc.exitcode<0)
            finally:cleanup(proc,r)
            before=row(p,s.state);proc,r=launch(str(p),key,a,call,1001,s.challenge,cc,None,counter)
            try:
                ok(name+' actual restarted process refusal before dispatch',msg(r)[:2]==('denied','STATE_INVALID'));finish(proc)
            finally:cleanup(proc,r)
            ok(name+' no second dispatch',counter.value==int(after));ok(name+' exact terminal unchanged',row(p,s.state)==before)
        s=st.begin(a,200);cc=code();call=url(a,s.state,cc);forbidden.extend([s.state.encode(),cc.encode()])
        clock=C.Value('q',1100);enter=C.Event();counter=C.Value('i',0);proc,r=launch(str(p),key,a,call,1100,s.challenge,cc,None,counter,clock=clock,enter=enter)
        try:
            ok('lock-delay child opened',msg(r)[0]=='opened')
            with sqlite3.connect(p,isolation_level=None) as guard:
                guard.execute('BEGIN IMMEDIATE');enter.set();ok('actual writer lock during child attempt',msg(r)[0]=='attempt')
                time.sleep(.1);clock.value=1200;guard.execute('COMMIT')
            ok('post-lock time expiry denial before dispatch',msg(r)[:2]==('denied','STATE_EXPIRED'));finish(proc)
        finally:enter.set();cleanup(proc,r)
        ok('post-lock no dispatch',counter.value==0)
        ok('post-lock expiry persisted and verifier cleared',row(p,s.state)['phase']=='EXPIRED' and row(p,s.state)['ciphertext'] is None)
        ok('process-history state code key absent',absent(files(p),forbidden))
if __name__=='__main__':
    sequential();integrity();processes()
    print('SUMMARY',len(checks),'/',len(checks),flush=True)
    Path('checks.json').write_text(json.dumps({'checks':checks,'count':len(checks)},indent=2))
