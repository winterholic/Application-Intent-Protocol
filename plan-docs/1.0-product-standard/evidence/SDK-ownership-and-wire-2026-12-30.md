# Product SDK ownership and wire response consistency — 2026-12-30

Scope ARCH-01/02/03, LANG-02, SDK-02/03, DX-01, RC-04. No DSL, canonical or legacy fingerprint, public SDK export, wire format, auth model, migration, release, or CI trigger change. No checklist DONE promotion.

## Implementation checkpoints
- fae3f191019b1416ebe4b3bc7d2ff4f384219e0b: TypeScript and Python decoders reject duplicate decoded JSON members on HTTP, read/operation SSE, event/query WebSocket; nested members, Unicode escaped duplicates, invalid values and existing error/request-ID paths. Normal JSON semantics unchanged. New tests integrated into fast manual gate and portable TS list.
- b787f1dba6026d753612be3afd38b561a54a8196: inspected actual public TS entrypoint closure, 16 source modules including three existing product files. Moved all 13 historical implementation files (2 engine, 11 transport) to product/sdk/engine and product/sdk/transport; public imports now product-local. Old paths are thin compatibility re-exports, not duplicate implementations. Kept independent historical fixtures, generated bindings, Rust modules, toolchain and public npm paths. No generated contract bytes or Rust parser changes.
- d0f5c6764f4c54d50c84415f9042d62d8dae0da9: tsc rootDir is product/sdk, staging retains product/sdk layout. A real external-import negative control confirms compiler refusal and incomplete output removal. Default product packaging includes all promoted sources explicitly plus recursive source snapshot; added mutation controls. Mapped three previously unlisted existing wire cases (base-url-trailing, stream-business-refusal, messages-presence) to matching existing rows without dropping coverage.

## Actual clean disposable checkout evidence
Vercel temporary nonpersistent sandbox, one vCPU, Node v24.24.0, Python 3.14.4; locked npm ci installed tsc 7.0.2. No production resources or DB touched. First sandbox elapsed at its timeout; second sandbox verifies final candidate.

| Candidate | Executed check | Result |
| --- | --- | --- |
| fae3f19 | node --experimental-strip-types --test spikes/spike-v6-transport/client/wire-json.test.ts | 19/19 |
| fae3f19 | python3 -W error::ResourceWarning -m unittest product.tests.python_sdk_wire_json_test | 4/4 |
| fae3f19 | Node SDK transport/stream/WS/recovery/managed plus product SDK wire parity and relocation | 319/319 |
| b787f1d | same Node suite plus wire-json | 338/338 |
| b787f1d | bash tools/verify.sh --portable | Node 133/133, Python job-data 8/8, Python worker ABI 16/16 |
| b787f1d | SDK packaging, boundaries, parity matrix | 42/43; missing three pre-existing matrix scenario mappings |
| b787f1d | node tools/audit-product-standard.mjs --self-test --json | 103 new, 126 historical, 183 edges, 10/10 controls, 0 errors |
| d0f5c67 | node --experimental-strip-types --test --test-concurrency=2 product/tests/sdk-package.test.mjs product/tests/package-boundaries.test.mjs product/tests/sdk-parity-matrix.test.mjs | 46/46; real tsc build, offline npm pack/install and installed runtime/strict typing; compiler source-root negative test |
| d0f5c67 | scoped Python SDK runtime suites (explicit exclusions below) | 250/250 |

Node transport suite files: wire-json (second run only), json-validation, websocket, query-websocket, operation-stream, read-sse-refusal, hardening, recovery, session, unsettled-codes, request-id, jobs, privacy, rag, infrastructure; product/tests/sdk-parity-wire.test.mjs, product/tests/sdk-relocation.test.mjs. Node suites overlap; do not sum as unique passing tests. The final package suite uses controlled binary fixtures for bundle input checks, not an actual Rust executable.

The initial broad Python command reported 254 tests run with five errors: three GeneratedSdkTest cases need cargo, PackageSmokeTest failed at uv build in restricted environment, ReadRowValidationTest setup requires generation. The final explicit scoped Python suite includes python_sdk_test, python_sdk_operation_stream_test, python_sdk_read_sse_test, python_sdk_read_ws_test, python_sdk_event_ws_test, python_sdk_compatibility_reads_test, python_sdk_privacy_test, python_sdk_privacy_erase_consistency_test, python_sdk_infrastructure_test, python_sdk_declarations_test, python_sdk_contract_test, python_sdk_tenant_test, python_sdk_on_behalf_of_test, python_sdk_wire_json_test. Excluded GeneratedSdkTest and PackageSmokeTest by class (four known tests); omitted python_sdk_read_rows_test because its class setup needs native codegen. These exclusions are not changes to repository verification or passed release evidence. Real generated binding, Python clean wheel install, Rust compilation and DB/RC remain unverified.

## Remaining acceptance
SDK closure no longer traverses historical source directories. TypeScript public paths stable and installed package tests passed. This does not complete Rust spike ownership (7 normal dependencies), SDK toolchain move, clean Rust feature graph, real database support, independent product scenarios, or all UX0–UX5 acceptance. Existing Time/Url TS create never and canonical acceptsValue=false conflict with existing v3 scalar parser test; correcting both affects contract representation/fingerprints, so isolate for explicit compatibility decision. Provisioning derives Default while field serde defaults differ for omitted nested config; changing effective activation/security defaults requires review, not an implicit change. Current checklist remains 3/103 DONE, 19 IN_PROGRESS, 81 BASELINE_REVIEW. No release or publication.
