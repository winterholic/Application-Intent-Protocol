"""Optional trusted-app callback-state/PKCE reference, not an AIP API.

Trusted caller supplies the authenticated session, pinned provider/client,
exact registered redirect and known expected subject. Only synthetic testing
is supported here. No provider exchange, URL fetch, cookie or JWT validation.
"""
from __future__ import annotations
import base64
from contextlib import contextmanager
from dataclasses import dataclass, field
import hashlib
import hmac
import json
import os
from pathlib import Path
import re
import secrets
import sqlite3
import stat
from typing import Callable
from urllib.parse import parse_qsl, urlsplit

from cryptography.exceptions import InvalidTag
from cryptography.hazmat.primitives.ciphers.aead import AESGCM

MAX_TIME = 2**53 - 1
STATE_FORMAT = re.compile(r"[A-Za-z0-9_-]{43}\Z")
VERIFIER_FORMAT = re.compile(r"[A-Za-z0-9._~-]{43,128}\Z")


class CallbackError(Exception):
    def __init__(self, code: str):
        super().__init__(code)
        self.code = code


def fail(code):
    raise CallbackError(code)


def valid_text(s, limit=512):
    return isinstance(s,str) and 0 < len(s) <= limit and all(32 < ord(c) < 127 for c in s)


def valid_time(t):
    return type(t) is int and 0 <= t <= MAX_TIME


def registered_https(s):
    if not valid_text(s,1024) or '?' in s or '#' in s or '\\' in s:
        return False
    try:
        u=urlsplit(s)
        return (u.scheme=='https' and bool(u.hostname) and u.username is None
                and u.password is None and u.port != 0 and bool(u.path))
    except ValueError:
        return False


@dataclass(frozen=True)
class CallbackBinding:
    session: str = field(repr=False)
    issuer: str = field(repr=False)
    client: str = field(repr=False)
    redirect: str = field(repr=False)
    subject: str = field(repr=False)

    def validate(self):
        if not all(valid_text(s) for s in (self.session,self.client,self.subject)):
            fail("BAD_BINDING")
        if not registered_https(self.issuer) or not registered_https(self.redirect):
            fail("BAD_BINDING")


@dataclass(frozen=True)
class AuthorizationStart:
    state: str = field(repr=False)
    challenge: str = field(repr=False)
    expires: int
    method: str = "S256"


@dataclass(frozen=True)
class ExchangeIntent:
    # Internal-only; must never be rendered to browser or logs.
    binding: CallbackBinding = field(repr=False)
    code: str = field(repr=False)
    verifier: str = field(repr=False)


def s256(verifier):
    if not isinstance(verifier,str) or VERIFIER_FORMAT.fullmatch(verifier) is None:
        fail("BAD_VERIFIER")
    return base64.urlsafe_b64encode(hashlib.sha256(verifier.encode('ascii')).digest()).decode('ascii').rstrip('=')


def state_digest(state):
    if not isinstance(state,str) or STATE_FORMAT.fullmatch(state) is None:
        fail("STATE_INVALID")
    return hashlib.sha256(state.encode('ascii')).digest()


def parse_callback(binding, raw):
    # Exact raw registered redirect before query, not a prefix/origin check.
    binding.validate()
    if not valid_text(raw, 8192) or '#' in raw or '\\' in raw:
        fail("BAD_CALLBACK")
    endpoint,sep,query=raw.partition('?')
    if not sep or endpoint != binding.redirect:
        fail("CALLBACK_URI")
    if re.search(r"%(?![0-9A-Fa-f]{2})",query):
        fail("BAD_CALLBACK")
    try:
        pairs=parse_qsl(query,keep_blank_values=True,strict_parsing=True,
                        max_num_fields=2,encoding='utf-8',errors='strict')
    except (ValueError,UnicodeError):
        fail("BAD_CALLBACK")
    if len(pairs)!=2 or {k for k,_ in pairs}!={'state','code'}:
        fail("BAD_CALLBACK")
    params=dict(pairs)
    if not valid_text(params['code'],2048):
        fail("BAD_CALLBACK")
    return state_digest(params['state']),params['code']


class CallbackStore:
    def __init__(self,path:Path,key:bytes,key_id:str,clock:Callable[[],int],*,initialize=False):
        if not isinstance(key,bytes) or len(key)!=32 or not valid_text(key_id,64):
            fail("BAD_KEY")
        self._path=Path(path);self._key=AESGCM(key);self._key_id=key_id;self._clock=clock
        try:
            parent=self._path.parent.lstat()
            if not stat.S_ISDIR(parent.st_mode) or parent.st_uid!=os.getuid() or parent.st_mode&0o077:
                fail("PRIVATE_PATH_REQUIRED")
            if initialize:
                fd=os.open(self._path,os.O_CREAT|os.O_EXCL|os.O_WRONLY|os.O_NOFOLLOW,0o600)
                os.close(fd)
            info=self._path.lstat()
            if not stat.S_ISREG(info.st_mode) or info.st_uid!=os.getuid() or info.st_mode&0o077 or info.st_nlink!=1:
                fail("PRIVATE_PATH_REQUIRED")
        except (OSError,ValueError):
            fail("PRIVATE_PATH_REQUIRED")
        with self._tx() as c:
            if initialize:
                c.execute("""CREATE TABLE callback_state (
                    state_hash BLOB PRIMARY KEY CHECK(length(state_hash)=32),
                    session TEXT NOT NULL, issuer TEXT NOT NULL, client TEXT NOT NULL,
                    redirect TEXT NOT NULL, subject TEXT NOT NULL,
                    key_id TEXT NOT NULL, challenge TEXT NOT NULL,
                    expires INTEGER NOT NULL,
                    version INTEGER NOT NULL CHECK(version>0),
                    phase TEXT NOT NULL CHECK(phase IN ('PENDING','CONSUMED','EXPIRED')),
                    nonce BLOB, ciphertext BLOB,
                    CHECK ((phase='PENDING' AND nonce IS NOT NULL AND length(nonce)=12
                        AND ciphertext IS NOT NULL) OR
                        (phase!='PENDING' AND nonce IS NULL AND ciphertext IS NULL))
                )""")
            else:
                c.execute("SELECT state_hash,phase,version,ciphertext FROM callback_state LIMIT 0")

    @contextmanager
    def _tx(self):
        c=None
        try:
            c=sqlite3.connect(self._path, timeout=1,isolation_level=None)
            c.row_factory=sqlite3.Row
            c.execute("PRAGMA trusted_schema=OFF")
            c.execute("PRAGMA synchronous=FULL")
            c.execute("PRAGMA secure_delete=ON")
            if c.execute("PRAGMA journal_mode").fetchone()[0]!='delete':
                fail("STORE_CONFIGURATION")
            c.execute("BEGIN IMMEDIATE")
            yield c
            c.execute("COMMIT")
        except CallbackError:
            self._rollback(c)
            raise
        except (sqlite3.Error,OSError,ValueError,OverflowError,TypeError):
            self._rollback(c)
            fail("STORE_UNAVAILABLE")
        finally:
            if c is not None:
                try:c.close()
                except sqlite3.Error:pass

    @staticmethod
    def _rollback(c):
        if c is not None:
            try:
                if c.in_transaction:c.rollback()
            except sqlite3.Error:pass

    def _now(self):
        t=self._clock()
        if not valid_time(t):
            fail("BAD_CLOCK")
        return t

    @staticmethod
    def _aad(r):
        return json.dumps(["trusted-callback-v1",r["state_hash"].hex()] + [r[k] for k in (
            "session","issuer","client","redirect","subject","key_id","challenge",
            "expires","version","phase")],separators=(',',':')).encode('utf-8')

    def _decrypt(self,r):
        if r["key_id"]!=self._key_id:
            fail("STORE_INTEGRITY")
        try:
            verifier=self._key.decrypt(r["nonce"],r["ciphertext"],self._aad(r)).decode('ascii')
            if VERIFIER_FORMAT.fullmatch(verifier) is None or not hmac.compare_digest(s256(verifier),r["challenge"]):
                fail("STORE_INTEGRITY")
            return verifier
        except (InvalidTag,ValueError,TypeError,UnicodeError,AttributeError):
            fail("STORE_INTEGRITY")

    def begin(self,binding:CallbackBinding,ttl:int=120_000)->AuthorizationStart:
        binding.validate()
        if type(ttl) is not int or not 1<=ttl<=300_000:
            fail("BAD_TTL")
        with self._tx() as c:
            now=self._now()
            if now+ttl>MAX_TIME:
                fail("BAD_TTL")
            state=secrets.token_urlsafe(32)
            verifier=secrets.token_urlsafe(64)  # 86 RFC7636 unreserved ASCII chars
            challenge=s256(verifier)
            r=dict(state_hash=state_digest(state),session=binding.session,issuer=binding.issuer,
                   client=binding.client,redirect=binding.redirect,subject=binding.subject,
                   key_id=self._key_id,challenge=challenge,expires=now+ttl,
                   version=1,phase="PENDING",nonce=os.urandom(12))
            r["ciphertext"]=self._key.encrypt(r["nonce"],verifier.encode('ascii'),self._aad(r))
            c.execute("""INSERT INTO callback_state(state_hash,session,issuer,client,redirect,subject,
                key_id,challenge,expires,version,phase,nonce,ciphertext)
                VALUES(:state_hash,:session,:issuer,:client,:redirect,:subject,:key_id,:challenge,
                :expires,:version,:phase,:nonce,:ciphertext)""",r)
            # Only public state/challenge returned for the authorization request.
            # The verifier stays encrypted at rest until one atomic consume.
            return AuthorizationStart(state,challenge,r["expires"])

    def _terminal(self,c,r,phase,now):
        # Explicit version, phase, full binding AND validity fence. For EXPIRED,
        # require the opposite time inequality. All values are parameterized.
        predicate="expires>?" if phase=="CONSUMED" else "expires<=?"
        result=c.execute("""UPDATE callback_state SET version=version+1,phase=?,nonce=NULL,ciphertext=NULL
            WHERE state_hash=? AND session=? AND issuer=? AND client=? AND redirect=?
              AND subject=? AND key_id=? AND version=? AND phase='PENDING' AND """+predicate,
            (phase,)+tuple(r[k] for k in ("state_hash","session","issuer","client","redirect",
                                         "subject","key_id","version"))+(now,))
        if result.rowcount!=1:
            fail("STATE_INVALID")

    def consume(self, binding:CallbackBinding, callback_url:str)->ExchangeIntent:
        digest,code=parse_callback(binding,callback_url)
        expired=False
        with self._tx() as c:
            now=self._now() # after actual SQLite writer lock acquisition
            row=c.execute("SELECT * FROM callback_state WHERE state_hash=?",(digest,)).fetchone()
            if row is None:
                fail("STATE_INVALID")
            r=dict(row)
            if tuple(r[k] for k in ("session","issuer","client","redirect","subject"))!=(
                binding.session,binding.issuer,binding.client,binding.redirect,binding.subject):
                fail("STATE_INVALID")
            # Terminal states are opaque and cannot produce an exchange intent.
            if r["phase"]!="PENDING":
                fail("STATE_INVALID")
            verifier=self._decrypt(r) # authenticates binding, version, phase, challenge and expiry
            if r["expires"]<=now:
                self._terminal(c,r,"EXPIRED",now)
                expired=True
            else:
                # Mark consumed and clear verifier before returning an intent.
                # A crash/unknown commit is never evidence that exchange is retryable.
                self._terminal(c,r,"CONSUMED",now)
                return ExchangeIntent(binding,code,verifier)
        if expired:
            fail("STATE_EXPIRED")
        fail("STATE_INVALID")
