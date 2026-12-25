"""Opt-in local trusted-app reference. No HTTP endpoint or production credential integration.

AES-GCM via installed cryptography; DB contains only ciphertext and operational
binding metadata. Caller must supply authenticated Binding/VerifiedGrant after
real identity/account/scope validation, and a separately protected 32-byte key.
"""
from __future__ import annotations
from contextlib import contextmanager
from dataclasses import dataclass, field
import json
import hmac
import os
from pathlib import Path
import sqlite3
import stat
from typing import Callable
from cryptography.exceptions import InvalidTag
from cryptography.hazmat.primitives.ciphers.aead import AESGCM

MAX_TOKEN = 16384
MAX_TIME = 2**53 - 1
PHASES = frozenset(("ACTIVE", "LEASED", "UNCERTAIN", "REVOKED", "EXPIRED"))


class VaultError(Exception):
    """Code-only error; no underlying SQL, token, key, or binding is emitted."""
    def __init__(self, code: str):
        super().__init__(code)
        self.code = code


def fail(code):
    raise VaultError(code)


def textval(s, limit=512):
    return isinstance(s, str) and 0 < len(s) <= limit and all(ord(c) >= 32 and ord(c) != 127 for c in s)


def timeval(n):
    return type(n) is int and 0 <= n <= MAX_TIME


@dataclass(frozen=True)
class Binding:
    # All supplied from trusted authenticated context; never from a raw HTTP body.
    session: str
    issuer: str
    client: str
    subject: str
    scopes: tuple[str, ...]

    def validate(self):
        if not all(textval(v) for v in (self.session, self.issuer, self.client, self.subject)):
            fail("BAD_BINDING")
        if not isinstance(self.scopes, tuple) or not 1 <= len(self.scopes) <= 32:
            fail("BAD_BINDING")
        if not all(textval(s, 128) for s in self.scopes) or tuple(sorted(set(self.scopes))) != self.scopes:
            fail("BAD_BINDING")

    def scope_json(self):
        return json.dumps(self.scopes, separators=(",", ":"), ensure_ascii=False)


@dataclass(frozen=True)
class VerifiedGrant:
    # Trusted adapter validates actual provider identity/scope before construction.
    # repr=False so ordinary exception/repr logging never carries token bytes.
    binding: Binding = field(repr=False)
    access_token: str = field(repr=False)
    refresh_token: str = field(repr=False)
    access_expires: int
    refresh_expires: int

    def validate(self, now):
        self.binding.validate()
        if not (textval(self.access_token, MAX_TOKEN) and textval(self.refresh_token, MAX_TOKEN)):
            fail("BAD_GRANT")
        if not (timeval(self.access_expires) and timeval(self.refresh_expires)
                and now < self.access_expires <= self.refresh_expires):
            fail("BAD_GRANT")


@dataclass(frozen=True)
class Lease:
    binding: Binding = field(repr=False)
    version: int
    lease_id: str = field(repr=False)
    deadline: int
    refresh_token: str = field(repr=False)


class Vault:
    def __init__(self, path: Path, key: bytes, key_id: str, clock: Callable[[], int],
                 *, initialize: bool = False):
        if not isinstance(key, bytes) or len(key) != 32 or not textval(key_id, 64):
            fail("BAD_KEY")
        self._aead = AESGCM(key)
        self._key_id = key_id
        self._clock = clock
        self._path = Path(path)
        # Local-only private filesystem, never a shared untrusted path. The
        # app/OS must protect the directory against same-uid malicious writers.
        try:
            parent = self._path.parent.lstat()
            if not stat.S_ISDIR(parent.st_mode) or parent.st_uid != os.getuid() or parent.st_mode & 0o077:
                fail("PRIVATE_PATH_REQUIRED")
            if initialize:
                fd = os.open(self._path, os.O_CREAT | os.O_EXCL | os.O_WRONLY | os.O_NOFOLLOW, 0o600)
                os.close(fd)
            st = self._path.lstat()
            if not stat.S_ISREG(st.st_mode) or st.st_uid != os.getuid() or st.st_mode & 0o077 or st.st_nlink != 1:
                fail("PRIVATE_PATH_REQUIRED")
        except (OSError, ValueError):
            fail("PRIVATE_PATH_REQUIRED")
        if initialize:
            with self._tx() as c:
                c.execute("""
CREATE TABLE vault (
 session TEXT PRIMARY KEY,
 issuer TEXT NOT NULL,
 client TEXT NOT NULL,
 subject TEXT NOT NULL,
 scopes TEXT NOT NULL,
 key_id TEXT NOT NULL,
 version INTEGER NOT NULL CHECK (version > 0),
 phase TEXT NOT NULL CHECK (phase IN ('ACTIVE','LEASED','UNCERTAIN','REVOKED','EXPIRED')),
 deadline INTEGER,
 lease_id TEXT,
 access_expires INTEGER,
 refresh_expires INTEGER,
 nonce BLOB,
 ciphertext BLOB,
 CHECK ((phase='LEASED' AND lease_id IS NOT NULL AND deadline IS NOT NULL)
     OR (phase!='LEASED' AND lease_id IS NULL AND deadline IS NULL)),
 CHECK ((phase IN ('ACTIVE','LEASED') AND nonce IS NOT NULL AND ciphertext IS NOT NULL
     AND access_expires IS NOT NULL AND refresh_expires IS NOT NULL)
     OR (phase NOT IN ('ACTIVE','LEASED') AND nonce IS NULL AND ciphertext IS NULL
     AND access_expires IS NULL AND refresh_expires IS NULL))
);
""")
        else:
            with self._tx() as c:
                c.execute("SELECT version,phase,ciphertext FROM vault LIMIT 0")

    def _now(self):
        n = self._clock()
        if not timeval(n):
            fail("BAD_CLOCK")
        return n

    @contextmanager
    def _tx(self):
        conn = None
        try:
            conn = sqlite3.connect(self._path, timeout=1, isolation_level=None)
            conn.row_factory = sqlite3.Row
            conn.execute("PRAGMA trusted_schema=OFF")
            conn.execute("PRAGMA synchronous=FULL")
            conn.execute("PRAGMA secure_delete=ON")
            # DELETE rollback journal: local process locking; do not use on NFS.
            if conn.execute("PRAGMA journal_mode").fetchone()[0] != "delete":
                fail("STORE_CONFIGURATION")
            conn.execute("BEGIN IMMEDIATE")
            yield conn
            if conn.in_transaction:
                conn.execute("COMMIT")
        except VaultError:
            if conn is not None and conn.in_transaction:
                conn.rollback()
            raise
        except (sqlite3.Error, OSError, ValueError, OverflowError):
            if conn is not None and conn.in_transaction:
                conn.rollback()
            fail("STORE_UNAVAILABLE")
        finally:
            if conn is not None:
                conn.close()

    @staticmethod
    def _aad(r):
        # Immutable identity and mutable state metadata authenticated with tokens.
        return json.dumps(["trusted-vault-v1"] + [r[k] for k in (
            "session","issuer","client","subject","scopes","key_id","version",
            "phase","deadline","lease_id","access_expires","refresh_expires")],
            separators=(",", ":"), ensure_ascii=False).encode("utf-8")

    def _seal(self, r, access, refresh):
        r["nonce"] = os.urandom(12)  # independent random nonce per AEAD operation
        try:
            r["ciphertext"] = self._aead.encrypt(
                r["nonce"], json.dumps([access, refresh], separators=(",", ":")).encode(),
                self._aad(r))
        except (ValueError, OverflowError):
            fail("STORE_UNAVAILABLE")

    def _open(self, r):
        if r["key_id"] != self._key_id:
            fail("STORE_INTEGRITY")
        try:
            tokens = json.loads(self._aead.decrypt(r["nonce"], r["ciphertext"], self._aad(r)))
            if not (isinstance(tokens, list) and len(tokens) == 2 and all(textval(t, MAX_TOKEN) for t in tokens)):
                fail("STORE_INTEGRITY")
            return tokens
        except (InvalidTag, ValueError, TypeError, UnicodeError):
            fail("STORE_INTEGRITY")

    def _row(self, c, binding):
        binding.validate()
        r = c.execute("SELECT * FROM vault WHERE session=?", (binding.session,)).fetchone()
        if r is None:
            fail("NOT_LINKED")
        if tuple(r[k] for k in ("issuer","client","subject","scopes")) != (
                binding.issuer,binding.client,binding.subject,binding.scope_json()):
            fail("NOT_LINKED")
        return dict(r)

    def _cas(self, c, old, new):
        # BEGIN IMMEDIATE serializes SQLite writers; the predicate is still
        # explicit, and stale leases cannot settle after another transition.
        result = c.execute("""UPDATE vault SET version=?,phase=?,deadline=?,lease_id=?,
            access_expires=?,refresh_expires=?,nonce=?,ciphertext=?
            WHERE session=? AND issuer=? AND client=? AND subject=? AND scopes=?
              AND key_id=? AND version=? AND phase=? AND lease_id IS ?""",
            tuple(new[k] for k in ("version","phase","deadline","lease_id",
                "access_expires","refresh_expires","nonce","ciphertext")) +
            tuple(old[k] for k in ("session","issuer","client","subject","scopes","key_id",
                "version","phase","lease_id")))
        if result.rowcount != 1:
            fail("STALE_LEASE")

    def _tombstone(self, c, old, phase):
        new = dict(old, version=old["version"]+1, phase=phase, deadline=None,
                   lease_id=None, access_expires=None, refresh_expires=None,
                   nonce=None, ciphertext=None)
        self._cas(c, old, new)

    def _check_live(self, c, r, now):
        """Return code after durable transitions; caller raises outside tx so
        tombstones commit even though access is refused."""
        if r["phase"] not in ("ACTIVE","LEASED"):
            return r["phase"]
        self._open(r)  # don't trust mutable metadata without AEAD authentication
        if r["phase"] == "LEASED" and r["deadline"] <= now:
            self._tombstone(c, r, "UNCERTAIN")
            return "UNCERTAIN"
        if r["refresh_expires"] <= now:
            self._tombstone(c, r, "EXPIRED")
            return "EXPIRED"
        return None

    def link(self, grant: VerifiedGrant):
        b = grant.binding
        with self._tx() as c:
            now = self._now()
            grant.validate(now)
            if c.execute("SELECT 1 FROM vault WHERE session=?", (b.session,)).fetchone():
                # Never overwrite or revive a tombstone; trusted reauthorization
                # must create a fresh session identity.
                fail("SESSION_OCCUPIED")
            r = dict(session=b.session, issuer=b.issuer, client=b.client, subject=b.subject,
                     scopes=b.scope_json(), key_id=self._key_id, version=1, phase="ACTIVE",
                     deadline=None, lease_id=None, access_expires=grant.access_expires,
                     refresh_expires=grant.refresh_expires)
            self._seal(r, grant.access_token, grant.refresh_token)
            c.execute("""INSERT INTO vault(session,issuer,client,subject,scopes,key_id,
                version,phase,deadline,lease_id,access_expires,refresh_expires,nonce,ciphertext)
                VALUES(:session,:issuer,:client,:subject,:scopes,:key_id,:version,:phase,
                :deadline,:lease_id,:access_expires,:refresh_expires,:nonce,:ciphertext)""",r)

    def access(self, binding: Binding):
        with self._tx() as c:
            now = self._now()
            r = self._row(c,binding)
            code = self._check_live(c,r,now)
            if code is None:
                if r["phase"] == "LEASED":
                    code = "REFRESH_BUSY"
                elif r["access_expires"] <= now:
                    code = "ACCESS_EXPIRED"
                else:
                    return self._open(r)[0]
        fail(code)

    def claim(self, binding: Binding, ttl: int) -> Lease:
        if type(ttl) is not int or not 1 <= ttl <= 60_000:
            fail("BAD_LEASE_TTL")
        with self._tx() as c:
            now = self._now()
            if now+ttl > MAX_TIME:
                fail("BAD_LEASE_TTL")
            old = self._row(c,binding)
            code = self._check_live(c,old,now)
            if code is None:
                if old["phase"] == "LEASED":
                    code = "REFRESH_BUSY"
                else:
                    access, refresh = self._open(old)
                    deadline=min(now+ttl,old["refresh_expires"])
                    new=dict(old,phase="LEASED",version=old["version"]+1,
                             deadline=deadline, lease_id=os.urandom(24).hex())
                    self._seal(new,access,refresh)
                    self._cas(c,old,new)
                    return Lease(binding,new["version"],new["lease_id"],deadline,refresh)
        fail(code)

    def _lease_row(self,c,lease,now):
        r=self._row(c,lease.binding)
        # Identity, version and lease together fence all stale/duplicated outcomes.
        if (r["phase"],r["version"],r["lease_id"],r["deadline"]) != (
                "LEASED",lease.version,lease.lease_id,lease.deadline):
            fail("STALE_LEASE")
        code=self._check_live(c,r,now)
        if code is None and (not isinstance(lease.refresh_token,str) or not hmac.compare_digest(
                self._open(r)[1].encode(),lease.refresh_token.encode())):
            fail("STALE_LEASE")
        return r,code

    def settle(self, lease: Lease, verified: VerifiedGrant):
        with self._tx() as c:
            now=self._now()
            old,code=self._lease_row(c,lease,now)
            if code is None:
                try:
                    verified.validate(now)
                    if verified.binding != lease.binding:
                        fail("GRANT_BINDING_MISMATCH")
                except VaultError:
                    # Provider might already have spent the old refresh token.
                    self._tombstone(c,old,"UNCERTAIN")
                    code="GRANT_REFUSED_UNCERTAIN"
                else:
                    new=dict(old,version=old["version"]+1,phase="ACTIVE",lease_id=None,
                             deadline=None,access_expires=verified.access_expires,
                             refresh_expires=verified.refresh_expires)
                    self._seal(new,verified.access_token,verified.refresh_token)
                    self._cas(c,old,new)
                    return
        fail(code)

    def ambiguous(self, lease: Lease):
        # Never auto-retry refresh after a lost/uncertain external outcome.
        with self._tx() as c:
            now=self._now()
            old,code=self._lease_row(c,lease,now)
            if code is None:
                self._tombstone(c,old,"UNCERTAIN")
                return
        fail(code)

    def revoke(self,binding: Binding):
        with self._tx() as c:
            old=self._row(c,binding)
            if old["phase"] == "REVOKED":
                return
            if old["phase"] in ("ACTIVE","LEASED"):
                self._open(old)
            self._tombstone(c,old,"REVOKED")
