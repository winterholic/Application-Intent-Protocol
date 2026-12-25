"""Unexposed synthetic integration reference; all provider operations are LOCAL
fixture DB assertions, not OAuth token requests or authentication.
"""
from contextlib import contextmanager
from dataclasses import dataclass,field
import hashlib
import hmac
import json
import os
from pathlib import Path
import secrets
import sqlite3
from urllib.parse import urlencode
from callback_state import CallbackBinding,CallbackStore,ExchangeIntent,s256,CallbackError
from vault import Binding,Vault,VerifiedGrant,Lease,VaultError

class FixtureError(Exception):
    def __init__(self,code):super().__init__(code);self.code=code

def fail(code):raise FixtureError(code)

def digest(s):return hashlib.sha256(s.encode('utf-8')).digest()

def token():return 'fixture-'+secrets.token_urlsafe(48)

@dataclass(frozen=True)
class Config:
    issuer:str='https://fixture-issuer.invalid/realm'
    client:str='fixture-client'
    redirect:str='https://fixture-app.invalid/callback'
    scopes:tuple[str,...]=('openid','profile')
    def callback_binding(self,session,subject):
        return CallbackBinding(session,self.issuer,self.client,self.redirect,subject)
    def vault_binding(self,cb):
        # Only configured provider and exact redirect; scope is server-owned,
        # never read from a callback URL or a guest-controlled option.
        if (cb.issuer,cb.client,cb.redirect)!=(self.issuer,self.client,self.redirect):fail('FIXTURE_BINDING')
        return Binding(cb.session,cb.issuer,cb.client,cb.subject,self.scopes)

class Oracle:
    """A strict local grant oracle. Random high entropy synthetic codes/tokens
    are only digests in this model DB. It is NOT an OAuth provider, and application
    session binding here is an additional fixture restriction.
    """
    def __init__(self,path,config,now,initialize=False):
        self.path=Path(path);self.config=config;self.now=now
        if initialize:
            fd=os.open(self.path,os.O_CREAT|os.O_EXCL|os.O_WRONLY|os.O_NOFOLLOW,0o600);os.close(fd)
        with self.tx() as c:
            if initialize:
                c.execute("""CREATE TABLE codes(code_hash BLOB PRIMARY KEY, binding TEXT NOT NULL,
                    challenge TEXT NOT NULL, expires INTEGER NOT NULL, used INTEGER NOT NULL CHECK(used IN(0,1)))""")
                c.execute("""CREATE TABLE grants(session TEXT PRIMARY KEY, binding TEXT NOT NULL,
                    access_hash BLOB, refresh_hash BLOB, generation INTEGER NOT NULL,
                    revoked INTEGER NOT NULL CHECK(revoked IN(0,1)), exchanges INTEGER NOT NULL,
                    refreshes INTEGER NOT NULL, revocations INTEGER NOT NULL)""")
            else:c.execute("SELECT generation FROM grants LIMIT 0")

    @contextmanager
    def tx(self):
        c=None
        try:
            c=sqlite3.connect(self.path,timeout=1,isolation_level=None);c.row_factory=sqlite3.Row
            c.execute("PRAGMA synchronous=FULL");c.execute("BEGIN IMMEDIATE")
            yield c
            c.execute("COMMIT")
        except FixtureError:
            if c is not None and c.in_transaction:c.rollback()
            raise
        except sqlite3.Error:
            if c is not None and c.in_transaction:c.rollback()
            fail('FIXTURE_STORAGE')
        finally:
            if c is not None:c.close()

    def bind_text(self,b):
        return json.dumps([b.session,b.issuer,b.client,b.subject,list(b.scopes),self.config.redirect],separators=(',',':'))

    def issue(self,cb,challenge,expires):
        binding=self.config.vault_binding(cb);cval=token()
        with self.tx() as c:c.execute("INSERT INTO codes VALUES(?,?,?,?,0)",(digest(cval),self.bind_text(binding),challenge,expires))
        return cval

    def exchange(self,intent:ExchangeIntent):
        binding=self.config.vault_binding(intent.binding);text=self.bind_text(binding)
        with self.tx() as c:
            r=c.execute("SELECT * FROM codes WHERE code_hash=?",(digest(intent.code),)).fetchone()
            if (r is None or r['used'] or r['expires']<=self.now or r['binding']!=text
                    or not hmac.compare_digest(r['challenge'],s256(intent.verifier))):
                fail('FIXTURE_INVALID_GRANT')
            # Fixture provider refuses second session grant creation; explicit
            # reauthorization requires fresh session in the current app model.
            if c.execute("SELECT 1 FROM grants WHERE session=?",(binding.session,)).fetchone():
                fail('FIXTURE_INVALID_GRANT')
            a,rf=token(),token()
            updated=c.execute("UPDATE codes SET used=1 WHERE code_hash=? AND used=0",(digest(intent.code),))
            if updated.rowcount!=1:fail('FIXTURE_INVALID_GRANT')
            c.execute("INSERT INTO grants VALUES(?,?,?,?,1,0,1,0,0)",(binding.session,text,digest(a),digest(rf)))
            return VerifiedGrant(binding,a,rf,self.now+1000,self.now+4000)

    def refresh(self,lease:Lease):
        b=lease.binding;text=self.bind_text(b)
        with self.tx() as c:
            r=c.execute("SELECT * FROM grants WHERE session=?",(b.session,)).fetchone()
            if (r is None or r['revoked'] or r['binding']!=text or r['refresh_hash'] is None
                    or not hmac.compare_digest(r['refresh_hash'],digest(lease.refresh_token))):
                fail('FIXTURE_INVALID_GRANT')
            a,rf=token(),token()
            c.execute("UPDATE grants SET access_hash=?,refresh_hash=?,generation=generation+1,refreshes=refreshes+1 WHERE session=? AND generation=?",
                      (digest(a),digest(rf),b.session,r['generation']))
            return VerifiedGrant(b,a,rf,self.now+1000,self.now+4000)

    def access_valid(self,b,access):
        with self.tx() as c:
            r=c.execute("SELECT * FROM grants WHERE session=?",(b.session,)).fetchone()
            return (r is not None and not r['revoked'] and r['binding']==self.bind_text(b)
                    and r['access_hash'] is not None and hmac.compare_digest(r['access_hash'],digest(access)))

    def revoke(self,b):
        # Oracle-only account revocation, NOT a demonstration of remote token
        # revocation protocol or recovery/outbox.
        with self.tx() as c:
            r=c.execute("SELECT * FROM grants WHERE session=?",(b.session,)).fetchone()
            if r is None or r['binding']!=self.bind_text(b):fail('FIXTURE_INVALID_GRANT')
            if not r['revoked']:
                c.execute("UPDATE grants SET revoked=1,access_hash=NULL,refresh_hash=NULL,revocations=revocations+1 WHERE session=?",(b.session,))

@dataclass(frozen=True)
class Start:
    state:str=field(repr=False)
    callback:str=field(repr=False)
    code:str=field(repr=False)
    challenge:str=field(repr=False)

class Flow:
    def __init__(self,directory,callback_key,vault_key,now,initialize=False):
        self.dir=Path(directory);self.config=Config();self.now=now
        self.cb=CallbackStore(self.dir/'callback.sqlite',callback_key,'callback-key',lambda:now,initialize=initialize)
        self.vault=Vault(self.dir/'vault.sqlite',vault_key,'vault-key',lambda:now,initialize=initialize)
        self.oracle=Oracle(self.dir/'oracle.sqlite',self.config,now,initialize)
    def begin(self,binding):
        self.config.vault_binding(binding)
        start=self.cb.begin(binding,200)
        raw=self.oracle.issue(binding,start.challenge,start.expires)
        callback=binding.redirect+'?'+urlencode({'state':start.state,'code':raw})
        return Start(start.state,callback,raw,start.challenge)
    def consume(self,binding,callback):
        self.config.vault_binding(binding)
        return self.cb.consume(binding,callback)
    def exchange(self,intent):
        return self.oracle.exchange(intent)
    def link(self,binding,grant):
        exact=self.config.vault_binding(binding)
        if grant.binding!=exact:fail('FIXTURE_BINDING')
        self.vault.link(grant)
    def finish(self,binding,callback):
        # Intentionally no catch-and-resend: consume commits first,
        # provider-model exchange second, vault link last.
        intent=self.consume(binding,callback)
        grant=self.exchange(intent)
        self.link(binding,grant)
        return True
    def refresh(self,binding):
        b=self.config.vault_binding(binding)
        lease=self.vault.claim(b,200)
        try:grant=self.oracle.refresh(lease)
        except FixtureError:
            self.vault.ambiguous(lease);raise
        self.vault.settle(lease,grant)
        return True
    def revoke(self,binding):
        b=self.config.vault_binding(binding)
        self.vault.revoke(b)
        self.oracle.revoke(b)
