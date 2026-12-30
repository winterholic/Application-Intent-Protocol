# Independent workshop checkout — exploratory offline authoring receipt

**Classification: one independent agent session, exploratory authoring only.** No comparative benchmark, acceptance, formal release candidate, or deployment claim.

## Scope and setup

Candidate stage: `a384cdbbc97fce697b51aa6b6253894484e02d28`. Supplied feature-enabled CLI SHA-256 independently verified: `b1101ed08d7d30e2ed7b7055e83f3c828d5ea0d8fff6f83614f6e3b9dafcd76e`.

The author used the repository's AGENTS.md and public product guides (GETTING-STARTED, DEVELOPER-WORKFLOW, SDK, SUPPORT, definition-syntax) plus CLI help. No implementation, existing fixture source, previous trials or hidden benchmark data were inspected. No repository changes were made.

Phase 1 required a workshop member's own equipment checkout record, read/filter/sort and one state transition (OUT → RETURNED). Phase 2 added an optional condition note to the existing return transition and read projection, without expanding ownership policy or adding a worker or external action.

## Authored definitions

| Artifact | Physical lines | SHA-256 |
|---|---:|---|
| `phase1.aip` | 30 | `9461f0c6e56dcf085cb2bd6cc65442199e86f1b2864d8f7747eb20cda17ff415` |
| `phase2.aip` | 32 | `7eb4c66bf8147fca9eb8e2f56661c8a65db92b12d10c8cffd22571bd55638754` |

Phase 1 explicitly declared owner read and transition allow conditions, an ID-only apply with bulk limit 1, and read budget rows 40/depth 1/deadline 1s/cost 100. Phase 2 changed three locations (three inserted lines, one removed line): nullable `returnNote: Text(1..300)?`, read select addition, transition `patch returnNote`. No handwritten server or worker code.

For each phase N=1,2, ran:

```sh
aip service check phaseN.aip --for-postgres-init
aip service catalog phaseN.aip --public --wire decimal
aip service gen phaseN.aip --wire decimal --lang ts --out phaseN.ts
aip service gen phaseN.aip --wire decimal --lang python --out phaseN.py
```

**8/8 task CLI commands exited 0**, four additional CLI help invocations, zero failed attempts/repairs, no check diagnostics or advisories. Both check receipts reported `workers.required=false`. All catalog and generated binding fingerprints matched within each phase.

| Phase | Execution digest | Catalog / TS / Python fingerprint (decimal wire) |
|---|---|---|
| 1 | `2db5effca8edf9e4baa6154be7bb5e6440326108a78f81ca23916f252b1136db` | `9a64a551fa0480c00f144c73a652362d998db465682a38722a9544a2104a7c45` |
| 2 | `22161978b5e6c55a23341ed53eda9c48d18c30bb04e71ccb02c84d1a3cb3b4ab` | `941b8cf12e66f53a75e8a751b375b5efda308416057ebd650c31edae36e6a869` |

Phase 2 public declarations included nullable Text read field and patch descriptor `{"range":[1,300],"ty":"Text?"}`. Generated TypeScript exposed `returnNote: string | null` and optional patch `returnNote?: string | null`; generated Python used `Optional[str]` for the row and `NotRequired[Optional[str]]` for the patch. Generated TS grew from 45 to 50 lines, Python from 57 to 62 lines. Those are generated output counts, not authored code.

## Discoverability and boundaries

- GETTING-STARTED begins with copying a supplied example rather than showing how to author a minimal definition from a blank page. The definition-syntax card independently supplied explicit actor/resource, row policy, read exposure, transition, and nullable patch syntax; no syntax repair was needed.
- The card explicitly states that all four read-budget values and an apply bulk bound are required. The trial chose the documented field-change requirement rather than guessing partial-budget default syntax; partial read-budget behavior was **not tested**.
- The syntax card header still refers to the pre-promotion `spikes/spike-v1-fixture` generator path. This is a documentation discoverability issue, not a measured compiler failure.
- The normal product help distinguishes service commands from PoC commands. Public catalog's `declared-only` scope and `checked-on-call` authorization metadata do not demonstrate actual authorization enforcement.
- SUPPORT limits the formal supported DB to PostgreSQL 17. `--for-postgres-init` validates definition compatibility offline; no DB connection, migration, HTTP/SDK call, auth/owner rejection, TS/Python compilation, true runtime effect, partial override, live deployment or RC verification occurred.
- No token or elapsed-time benchmark was measured. No productivity, release readiness, or formal benchmark credit is inferred from this single session.
