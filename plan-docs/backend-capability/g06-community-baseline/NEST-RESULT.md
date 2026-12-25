# G06 Community NestJS actual 68-case reference
Exact unchanged common Community contract.py blob687e1cef87a85ebc9be46f77a111b97a2f7a9e75, cases.json blob2734c2dbe48d107e7d638c2d90ebbfb45d6c93e5, source pins AIP basis3af20bff90e8e179f794501f7a6ae7682d868e06; definition751c8d9351b6e88d75772f78d80a9934a0966a22, scenario.py9c788d54ab1a977eaf92086a40de300c9df00de2, scenario.ts cb9d6f68184bd05ef94ab5cb34259c96fc6f11d6, seed86a7d4d4f61834373bac8bb8d980466b4d5cd4df. Existing exact normalized FastAPI68/68 libfile_f06da9a2bbe08191a60aefb2eeaf39a8 and Django68/68 libfile_e36a561c803c81919db7eb5c60df3d8c. Existing native AIP APP01 canonical TS12/Py3 two repeats plus independent DB25/25 (RESULT.md eb9b5320eb36b6b69246ef702e3dd925c69e44d5, libfile_26a7df6f175081919d4f2c56936f47fb), different denominator, no duplicate native run.
Actual Node24.24.0/npm11.21.3, official Nest common/core/platform-express12.7.6, reflect-metadata0.2.2, rxjs7.8.2. Exact previously verified SaaS package.json blob67eb48f0876d586c5feb7244c9e4da54a19d15a7, package-lock.json blob9fe82cd1f3432eaddf2420c0ed4aae5295dbc695. npm ci with lifecycle scripts disabled, exact lock copied into guarded dedicated /tmp tmpfs, package/cache/source copy/temp SQLite DB auto removed. Workspace≥1.5GiB, tmpfs≥2GiB, actual memory available ~9GB. No project/global dependency change.
Actual official Nest controllers/routing/guard decorators applied in JS, Express adapter and actual loopback HTTP at OS-assigned ephemeral 127.0.0.1 port, Node built-in SQLite3.54.1 prepared statements and BEGIN IMMEDIATE, no TypeORM/Prisma or production ORM claim. Principal map synthetic, explicit app authorization/business policy and validation. Python independently reads DB in separate process read-only connection, exact HTTP status+JSON+ordered full tables including view receipt after all 68 shared operations, FK ON asserted from server connection and raw oracle foreign_key_check empty. 2/2 unittest methods incl fail-closed omission guard, no failures/skips. Node child exit0, temporary DB/cache deleted. No external host or real authentication. 
Coverage matches exact common Community test: draft/public/author/moderator visibility, mixed-publish transaction rolls back first successful mutation on invalid second, hide/restore, views idempotent replay, tied keyset cursor and row/bad-cursor refusal, comments offset/relations, public count vs own score sum, unique reaction, direct and nested comment revocation on parent moderation and restored visible-only children. Different normalized API shape/IDs/error code from native AIP, timestamps presence only, not all source workload or key handling. No PG concurrency/crash durability, real JWT/production, full commerce/community source app or performance/LOC claim. Spring Community NOT_RUN. G06 remains IN_PROGRESS.
Official primary docs (previous exact-framework baseline already verified):
- https://github.com/nestjs/nest/releases/tag/v12.7.6
- https://docs.nestjs.com/controllers
- https://docs.nestjs.com/guards
- https://docs.nestjs.com/fundamentals/execution-context
- https://nodejs.org/download/release/latest-v24.x/docs/api/sqlite.html
Reproduce with disposable deps:
  cd plan-docs/backend-capability/g06-community-baseline
  D=$(mktemp -d)
  cp ../g06-saas-baseline/nest/package.json ../g06-saas-baseline/nest/package-lock.json nest_community.cjs "$D/"
  (cd "$D" && npm ci --ignore-scripts --no-audit --no-fund --cache "$D/.npm-cache")
  G06_NEST_MODULE="$D/nest_community.cjs" G06_NEST_WORK="$D" python3 -B test_nest_community.py
  rm -rf "$D"
