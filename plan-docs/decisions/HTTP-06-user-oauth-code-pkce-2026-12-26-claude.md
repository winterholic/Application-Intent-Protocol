# HTTP-06 user OAuth authorization code with PKCE

Status: implemented 2026-12-27 (founder approved recommended designs as new public contracts). Author: Claude.

## Problem

Integrations could only call a provider with a server credential (`secret_header_env`, `oauth2` client credentials). A product that
acts for a signed-in user at a third party (read my mail, my drive) had to store the user's tokens as business data and hand them to
extensions. The platform had no state, PKCE, redirect, token encryption, refresh or revocation of its own, and the boundary note
`http06-user-oauth-boundary-2026-12-25.md` listed what a safe version must prove.

## Chosen design

- Config, not request input: top-level `user_oauth {encryption_key_env, key_id, key_version, providers[]}`. A provider fixes
  `authorize_url`, `token_url`, `revoke_url?`, the exact `redirect_uri`, scopes, client id and secret (env names), auth method,
  `flow_ttl_seconds`, timeout. The client secret and the key come through `secrets::var`.
- Four managed routes, principal session + contract fingerprint like `/jobs/*`: `/oauth/begin`, `/oauth/complete`, `/oauth/status`,
  `/oauth/unlink`. Bodies are exact (extra field is `WIRE.BAD_REQUEST`); a delegation header is refused.
- `begin`: 32-byte random `state`, 48-byte PKCE verifier, S256. Stored: SHA-256 of the state, owner, provider, expiry and the verifier
  sealed with AES-256-GCM (associated data: schema, owner/provider row id, field). A principal has at most 10 live flows.
- `complete`: the flow is consumed by one atomic statement that also checks owner and expiry (PostgreSQL `DELETE ... RETURNING`,
  MySQL `SELECT ... FOR UPDATE` then `DELETE` in one transaction). A replayed, foreign, expired or malformed state is one
  indistinguishable `WIRE.OAUTH_STATE_INVALID` and never reaches the provider; another principal's attempt does not burn the owner's flow.
  Token exchange pins the vetted address set and refuses redirects; the response parser rejects duplicate fields, non-Bearer types,
  bad scopes and header-unsafe tokens, clamps `expires_in` to 24 h.
- Storage: per (owner, provider) one row of sealed access and refresh tokens, expiry, scopes, `needs_reauth`. Both adapters; tables in
  the infrastructure schema (PostgreSQL, created at startup like the rate limiter) and the meta schema (MySQL, in the bootstrap and
  adoption DDL, checked at startup).
- Use: `integrations[].user_oauth = "<provider>"` on a fixed endpoint (not with `oauth2`, `stream` or an `authorization` header). A
  call takes the calling principal's access token; no principal or no link is `WIRE.USER_AUTHORIZATION_REQUIRED`, a certain not-sent
  refusal that is reopenable in the effect journal. The mapping is part of the integration fingerprint.
- Refresh: within 60 s of expiry, under a row lock held across the provider call (`FOR UPDATE`), so concurrent callers on any
  instance cost one request and the others re-read the fresh row. A rotated refresh token replaces the old one. `invalid_grant`
  drops the tokens and marks `needs_reauth`; an outage rolls back and changes nothing.
- Unlink: local delete first, then RFC 7009 revoke of the refresh token; the result tells whether the provider confirmed.
- New wire codes: `WIRE.OAUTH_STATE_INVALID` (Rq, never), `WIRE.OAUTH_EXCHANGE_FAILED` (Rq, never),
  `WIRE.OAUTH_PROVIDER_UNAVAILABLE` (Av, later), `WIRE.USER_AUTHORIZATION_REQUIRED` (Az, never). Too many flows is `WIRE.QUOTA_EXCEEDED`.
- SDKs: TypeScript `client.oauth.*`, Python `client.oauth.*`, with strict input and response validation (a link with an extra field,
  another provider, or a non-http authorize URL is a protocol error). No new DSL syntax, so DD-04 five-form parity is not involved.

## Alternatives rejected

- Letting the app pass `redirect_uri`, scopes or provider URLs per request: turns the platform into an open redirector and lets a
  caller pick where the client secret is sent.
- Storing the state in a cookie or a signed token: single use and principal binding need server state anyway.
- Handing the user's access token to the extension: any extension bug or log line would leak it; the broker already owns outbound
  credentials.
- An in-process mutex for refresh: wrong with more than one instance and with rotating refresh tokens, where a second refresh with
  the old token revokes the whole grant.
- Re-encrypting tokens on key change: needs two keys live at once and a migration job; relinking is the documented path for now.

## Residual limits

No real SaaS provider (Google, GitHub), no ID token or `nonce` validation (the link is an authorization, not a login), no device-code
flow, no re-encryption tool for key rotation, no periodic DNS refresh for the token endpoint, no operator CLI to list or purge links,
no per-provider rate limit on `begin`.
