# RT08 / RT05 — direct SDK object lifecycle input snapshot

Reviewed exact main `de09106cd031ddcbba43147e393168664fbe5c71`. The existing sign/start/part helpers already admit and snapshot own scalar data properties. Confirm/complete/abort previously reread caller-provided properties and accepted non-dense multipart input without applying the same local admission contract.

The narrow candidate reuses the existing own-data descriptor helper for confirm/complete/abort and converts the bounded dense multipart array into a snapshot of known number/etag data, preserving existing ascending order, size and text constraints. It does not change route, response, authorization, provider, worker or ledger behavior.

Original actual direct SDK callback regression: 6 of 8 expected local refusal controls failed, two positive controls passed. Candidate 8/8; full current infrastructure suite 52/52, no skips/failures, independently repeated by supervisor. Strict TypeScript 7.0.2 declaration/emit at the SDK entrypoint exit0. Exact baseline source/test `784a8dba1bb95ec48a2161b2f556dd940f7d7bc5` / `b952c673f92ab133d529e21b0cca96b2fbf7d747`; candidate `cc06e8d6fe8978dd6f9cb2b54ee708fd3330e910` / `4532cdfbf090067308e6f39b3a4217d54147dc29`. Fifteen exact source pins recorded. Existing ordinary data and snapshot-before-asynchronous-call controls pass. Raw archive `libfile_b313d28e72188191b4f7ce0df814216d`, SHA-256 `92f7dd2f736c9e57fd9b8958acb9bd9e26a53ccc0826dd602f51644747624e03`.

Actual provider IAM/CORS, multipart interruption and managed validation are not tested in this direct callback regression. RT05/RT08 remain IN_PROGRESS; no WBS or release change.
