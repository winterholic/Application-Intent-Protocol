# G-06 NestJS actual normalized SaaS baseline
Unchanged prior cases.json and contract_runner.py (basis 3af20bff90e8e179f794501f7a6ae7682d868e06, root integration 8feeea23). Actual Node24.24.0, npm11.21.3, official Nest common/core/platform-express 12.7.6; reflect-metadata0.2.2 and rxjs7.8.2; transitive exact lock with package integrities. Installed via approved registry in isolated scratch only, lifecycle scripts disabled. Offline npm ci replay succeeded.
- https://github.com/nestjs/nest/releases/tag/v12.7.6 (2026-12-22 official release; release list verified 2026-12-25)
- https://docs.nestjs.com/controllers (controllers and route metadata)
- https://docs.nestjs.com/guards (guard and execution-context authentication decision)
- https://docs.nestjs.com/fundamentals/execution-context (HTTP context)
- https://nodejs.org/download/release/latest-v24.x/docs/api/sqlite.html (SQLite DatabaseSync prepared statements, transaction via SQL)
Real Nest controller/route decorators applied in JavaScript, actual guard and Express adapter; local real HTTP listener binds only 127.0.0.1 to OS-assigned ephemeral port. Synthetic principal to DB member mapping, manual application tenant/role/field policy and validation; no real auth, no production. Node built-in SQLite 3.54.1 with FK ON, sequential transaction BEGIN IMMEDIATE, conditional scoped version increment and transactional receipt with unique key. No TypeORM, Prisma, Nest ORM integration or third-party driver; this is a Nest+Node SQLite reference. Exact independent Python read-only SQLite connection full ordered rows/count, status and body after every request, foreign_key_check empty, exact receipt actor/key/digest/result.
19/19 unchanged common cases; one unittest method. Additional control after shared run: actual trigger abort on receipt insert gives HTTP500 and unchanged all DB state, removing trigger permits same request once then replay with unchanged state. Not part of 19 denominator. Child exit 0, temp database deleted, no persistent listener.
Same normalized workload, not byte-for-byte AIP protocol or full acceptance parity; no real JWT, external services, identical database engine, concurrency, durability, performance/LOC claim. G06 remains IN_PROGRESS.
Reproduce:
  cd nest
  npm ci --ignore-scripts --no-audit --no-fund
  python3 -B test_nest.py
Fixture files and exact lock included; no node_modules/cache/database distribution. Oracle uses parent cases.json/contract_runner.py.

Raw actual source/test archive libfile_33152e9082bc81918f54c2cc77be1087 (22,037 B, SHA-256 1786ede19ffee1e255f1cccd81a9ef7d349adb65a57a55574f57dd48d9922b9c).
Isolated reference fixture only; no default project dependency or WBS promotion.
