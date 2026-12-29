# HTTP-03 / DX-01 ordinary SDK route prefix normalization (2026-12-29)

Candidate extends private cross-language stream validation `d4b1db3cae7a65c232e3508e14198812cd29b282` tree `24cf8838d0219025bcd8f83adcff2649ea3aec56` (original stage 7fbbd9ac), exact runtime/test code `aad7a909c1b3ed6d86ae0c8368a91408b62808e6` tree `a5d30ce7278f0fe5e36ea69594128333d2ffc1bf`. Ordinary existing public client behavior only, not new route, new protocol, auth policy or capability.

Public TypeScript connect delegates the base directly to transport. Session, read/write, managed, read SSE and operation stream build URLs by concatenating route strings starting with '/'. Python normalizes trailing slash and existing compatibility/query WebSocket clients do too. A copied deployment URL with terminal separator previously created missing-route requests even though path prefix is supported: strict localhost actual server observed /ts/base-url-trailing////session on TypeScript and the correct /py/base-url-trailing/session on Python. TypeScript stopped at that failed session; Python completed all seven ordinary routes.

Candidate normalizes only trailing separators at shared transport construction; preserves origin, path prefix, middle path separators, all routing/authorization/headers and other API behavior. Same case now works across session, typed read, write, sync operation, durable job status, event head and typed operation stream. Existing no-trailing-slash scenarios still pass. Query/socket existing normalization unchanged; no new auth, public URL scheme restriction or unsupported semantics.

Verified exact prior source/test closure 26/26 SHA-1. Actual expanded real local HTTP parity command:
```
node --test --test-reporter=spec product/tests/sdk-parity-wire.test.mjs
```
Baseline exact unchanged TS implementation: 38 PASS / 2 FAIL, actual wrong route and no result. Candidate 40/40 PASS (Node 24.24, Python 3.12, ~1.1s). Same ordered seven route requests, method/headers/body and expected typed values across independent synthetic peer. Existing cross-stream test-only proof included. Actual existing pinned tsc 7.0.2 strict noEmit public product/sdk/index.ts passed, using existing cached deps. Native current Rust service, DB, actual provider, clean installed generated binding and full RC are NOT_RUN. No SDK/HTTP acceptance item marked done.

Changed exact paths:
- `crates/aip-transport/client/transport.ts` `09d42782afee541da45843975c381e37a9320681`
- `product/tests/sdk-parity-wire.test.mjs` `f1bea649e747293355493cb5d81677d24e92ef45`
- `product/tests/sdk_parity_driver.py` `ee2ea25256e3a2f83d8c38c55cf0dc7ed33b1c6e`
- `product/tests/fixtures/sdk-parity-routes.json` `f540cd8063a0580dafa643a170f2c9906bcfe115`
