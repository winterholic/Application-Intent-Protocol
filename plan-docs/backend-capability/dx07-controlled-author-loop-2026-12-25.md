# DX-07 independent controlled native authoring experiment (2026-12-25)

Original DX-07: author definition → check/gen → invoke → diagnostics → amend, compare multiple agents' success, correction counts and token use. Two independent agents received the same functional request: author a worker-free PostgreSQL task list with scoped owner, bounded title and boolean done; actor A sees precisely two own rows and not B's; actual generated Python client plus malformed-request diagnostic. A third initially assigned read-only reviewer failed directory creation before authoring and was replaced; not counted as an experimental arm. All records synthetic, isolated local PG17.12 UTF8, native CLI cd1f3c232e620185a0d6318a6f7f15a67c8586b6 SHA256 0f94d0e738ef6f98ddafe4be3adea7c12bc6cfb8c63c9d1fa166b343eff0d251, current source documentation/SDK e025f2d3ba6817ecc0c1e3c0efb22f6e6c4789df; no managed worker, external provider or actual customer data.

| Metric | Independent arm A | Independent arm B |
| --- | --- | --- |
| Native check/gen successes / attempts | 2/2 each | 1/1 each |
| First definition bytes → final | 309 → 455 | 324 → 324 |
| Source definition edits after first candidate | 1 | 0 |
| Fixture attempts | 2, initial genuine owner-value assertion failure | 2, initial host Unix socket failure before AIP request |
| Final actual read isolation | A two rows; B one | A two rows; B one; anonymous zero |
| Actual malformed selection | WIRE.FIELD_NOT_EXPOSED, retry never, request ID matches service | Same; follow-up A success |
| Actual model metered tokens | Not exposed | Not exposed |
| Assigned payload UTF-8 bytes | 1,332 | 1,759 (includes extra recovery context) |
| Observed elapsed | 78.182 s candidate staging to final result, excludes docs/setup | 53 s candidate to teardown; 73 s first work to teardown |

Arm A first candidate passed check/gen and live A returned only own rows, but related Member field was null. Added Member owner-scoped id read exposure, then fresh check/gen and actual signed service/SDK read passed 3/3; no policy weakening. Arm B initial definition check/gen passed, first private PostgreSQL startup failed on Unix socket creation; one standard local TCP-only fixture correction, no definition change or AIP policy bypass. Fresh native init/principal binds/service and generated client passed A/B/anonymous and malformed diagnostic. Independently observed final SQL unchanged in both, all private processes stopped and own test data/key material removed.

Final functional task success 2/2, source definition correction counts [1,0]; first candidate end-to-end acceptance of A false, B true after environment-only recovery. The negative malformed-request case was intentional acceptance, not counted as author failure. Timing boundaries differ, payload bytes include different routing/environment context; no statistically valid relative speed or token inference. Prior source66a1fd8 separately measured two actual successful author agents plus lexical visible counts; these are not metered model tokens or comparable across experiments. No human walkthrough or broader managed workload inference.

Durable independent evidence: A 16,463-byte archive SHA256 eec8d48af57d057b44055a46b1515a36227306ecf50e07b0291aa974191dce88; B 12,418-byte archive SHA256 8b6fa102ad58c597f48809bbf17503df2b3814f26f759d1e314b2875bfc06630, B report blob 077004cebc2546f4875b10b2ac1af7b5a147d04e. Original raw receipts contain first/final definitions, exact commands, check/gen outputs, actual client/log/SQL observations and failure diagnostics, without private keys or persisted tokens. Both author loops independently complete under bounded fixture criteria. DX-07 remains IN_PROGRESS because actual metered token instrumentation is unavailable, not because either functional arm failed. No formal support/release status change.
