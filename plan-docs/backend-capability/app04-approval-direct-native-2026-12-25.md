# APP-04 standard approval direct native lifecycle — 2026-12-25

> Repository purification note: historical application-specific references were retired. Retained assertions describe historical design or evidence at the old revision, not current independent acceptance.

Canonical current WBS APP-04 [P1] IN_PROGRESS: 업무 승인·멀티테넌트 SaaS — 초대/역할/조직/승인/사용량/요금제. 수용: 타 tenant 공격, 장기 승인·재개·권한 변경.

Current remote main 49e1384c5e288a4b3173cea080dd3d74d4a914b2, canonical standard s06 definition from plan-docs/expressiveness-1.0/fixtures/s06_approval_flow.aip, exact remote+actual Git blob 56f5d742f0d846224b74cb89abd8be265bae6b2e. No source adaptations. Earlier G01 approval receipt was definition admission only; separate historical MySQL worker and historical application evidence (retired; not current proof) PoC are not current direct lifecycle evidence. Separate G06 actual SaaS and Teamdocs work retained; this is independent standard approval path, not rerunning those earlier scenarios.

Native retained current-compatible CLI source d0088adde91d7bcf629fe1287ba9f261b3ab5436 version 1.0.0 SHA256 943990adb92189ec3b8cb8ca149ee5f40028ee693f4e647adb29216eb180bce5, not fresh current main build. Latest native source comparison 637/639 Rust/Cargo file pins match (only unrelated object cleanup source/test differ); see included native source comparison from immediately preceding SEC11 exact current pin. Actual managed PostgreSQL17.12 high loopback port 55494 isolated database, UTF8, fsync/synchronous_commit on; Node24.24, real signed ephemeral JWT fixture, explicit two-organization Member/Approver/Doc declarations. All synthetic records, no real app/production data/provider/worker. Start >=3GiB available. Own PG stopped and data removed.

## Actual direct lifecycle: 10/10 TAP (9 subchecks + parent), no skipped or failed tests
1. Alpha/Beta row isolation via explicit declared Doc/org actor condition, actual signed owner read ids restricted to own organization; guest sees no rows/refusal, no default automatic tenant isolation claim.
2. Unauthorized regular submit WIRE.FORBIDDEN; approving draft WIRE.INVALID_STATE; self-approver cannot approve own submitted document WIRE.FORBIDDEN; nonapprover approve/reject WIRE.FORBIDDEN, foreign explicit ID approve/reject WIRE.MISSING_TARGET; full independent SQL and audit state unchanged on each refusal.
3. Actual owner submit DRAFT->SUBMITTED and exact actor/key/via/audit; same-key replay and repeat unchanged leave identical business state and no extra audit row.
4. Authorized approval stores APPROVED, reviewer actorId and server UTC review instant, actual before/after record; second approval WIRE.INVALID_STATE; forged status patch refuses and leaves full state/audit unchanged.
5. Authorized reject stores REJECTED, reviewer and review time, actual audit; rejected->approve and draft->reject refused invalid state.
6. Two concurrent authorized approvers same submitted target: one actual success, one WIRE.INVALID_STATE; exact one durable audit and reviewer equals winner.
7. Native service clean stop and restart on same PG; persisted pending SUBMITTED row unchanged. During downtime synthetic DBA deletes actor2's Approver row (fixture exposes no role mutation API). Upon restart old signed actor2 credential refused WIRE.FORBIDDEN; different still-authorized same-org actor7 approves, exact persistent audit, foreign row unaffected. This is direct persisted state and permission change BETWEEN requests; not worker job resume, long human wait or in-flight revocation.
8. Declared where-target bulk status SUBMITTED approves exactly same-org IDs [12,17,18]; independently verified foreign SUBMITTED row unchanged, all applicable Alpha rows transitioned and each durable audit actor/key/status.
9. 21-row bulk exceeds declaration cap20 WIRE.BULK_LIMIT, no business/audit mutation; mixed same-org valid first plus foreign target second atomic bundle refused and leaves exact full business/audit snapshot unchanged.

Real CLI/HTTP and direct SQL assertions in approval-native.test.mjs; raw TAP, per-request normalized outcomes, exact final DB states/audit rows (synthetic only), PG proof, source/hash pins and reproducible PG startup script included.

## Boundaries remaining
Full APP-04 remains IN_PROGRESS. This is the exact single-organization-per-actor standard approval fixture, declared explicit scope and approver relation; not generalized auto-isolation/multi-org membership rights. Teamdocs/G06 prior independent evidence is separate. No billing, quotas/plans, invitation transport/role-grant API, worker long waits, durable job restart or generic multi-level quorum/rejection precedence, expiry, compensation, persistent wait/signal DSL, redeploy/restore or precommit revocation-during-lock claim. No product/remote changes, no release certification or WBS promotion. SEC05-adjacent in-flight revocation test deliberately not attempted.
