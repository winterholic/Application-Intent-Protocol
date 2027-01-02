# NEXT-AREAS-2 decisions (2027-01-02)

Decided by the Claude supervisor under the founder's standing instruction ("그냥 중간에 나한테묻지말고 엥간하면 너가 추천에해당하는거로 골라 그리고 그게 우리 철학에 만 잘 맞으면 돼"). Every choice is the option the audit marked recommended, checked against docs/PRINCIPLES.md (one name per intent, compatibility rule: a facts key appears only when its syntax is used, fail closed, no new ABI without need). Production changes, irreversible data changes and package publication still go to the founder.

Source audit: `NEXT-AREAS-2-design-audit-2027-01-02.md` (copy of the read-only audit; §8 holds the full option text).

| ID | Item | Decision |
|---|---|---|
| D-1 | DATA-01 stored Int64/Float | A: reserved names `Int64`/`Float` allowed in field position; a user type of the same name wins (existing digests unchanged). Int64 on the wire is a decimal string, Float a finite binary64 JSON number. Sub (c): `-0` normalized to `0`. Sub (d): `sum` over Int64/Float excluded in the first package. |
| D-2 | DATA-01b List/Record storage | A: scalars first; List/Record (jsonb + CHECK) in a later separate package. |
| D-3 | DATA-04 server-owned internal writes | A: `operation job … { effect db; do { create/update/delete … } }` reusing transition effect syntax as a job body, executed by the server through the same host data ops; triggers, workflows and saga call it unchanged. |
| D-4 | HTTP-04 webhook responses | A: `respond.ack` and `respond.challenge` first, then `respond.result` (wait at most 4 s, fall back to today's 202, the job continues). The global request deadline is not changed. |
| D-5 | INT-01 provider swap contract | A: module + declarative adapter profile (JSON), no new DSL or ABI; swap equivalence proven with two different local stubs; real providers reported NOT_RUN separately. |
| D-6 | FLOW-03 approvals | A: `wait <signal> quorum N timeout D [on timeout continue]`, distinct signers only, one rejection ends it, outputs `approved/approvals/rejections/timedOut`. Sub (b): the rejection field is fixed as `approved` (Bool). |
| D-7 | FLOW-04 running workflows across redeploy | A: phase 1 = drain documentation + read-only stranded list + operator `repin` only when the planned digest is identical; phase 2 = replace the pin of waiting steps with the planned digest. |
