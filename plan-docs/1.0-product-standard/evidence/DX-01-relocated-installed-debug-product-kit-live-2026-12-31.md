# DX-01 / OPS-01 actual relocated installed debug kit live application

This is a bounded historical debug-artifact proof, not the current combined
release build, official published release, Python package, MySQL, external
auth/provider, Worker or full DX-01/OPS-01/RC acceptance.

Exact source package input 6930db14d1e5b5572f2c4f9e4e7565b722181cc4,
tree 18fe7c30d793d95aefc96a8a863403ba29a362ea. Its prior actual full
debug packaging receipt verified 9 artifacts and 493 source members; the
artifact is preserved separately. Exact immutable bundled linked runtime
1167cf655648fe3350963310822d85d8ffce506b, SHA256
be4e7ba1494afa5e0d6529292952a240f204188fead8356614508d8324282ed1;
actual npm tar SHA256
cc5917478cb4d38ba2a829ade059c13dd2c88b34ad6ff8f64d710bc00ada2650.
Source and release provenance remain distinct.

The independent neutral calibration application is authored in
`product/tests/manual/ordinary-relocated-product-kit-native.test.mjs`,
not derived from private/upstream app source. It copies the actual kit,
verifies all nine artifact sums, creates a new clean consumer directory
and uses only the bundled executable, npm tar and documented development
token tool. Fresh npm offline install; no source SDK imports or fallback
(the consumer verifies actual module resolution). The test harness alone
uses the repository's existing disposable database guard. No Worker or
third-party provider is configured. The app implements actual create/read
and review state transition with one definition and generated SDK.

Explicit manual command (outside mandatory native wildcard selectors):
provide the verified kit directory, the official pinned TypeScript
compiler and node type roots as `AIP_PRODUCT_KIT_DIR`, `AIP_TSC`,
`AIP_TS_TYPE_ROOTS`, and use an existing explicitly approved local
test-only PostgreSQL DSN, then:

```sh
node --test --test-concurrency=1 product/tests/manual/ordinary-relocated-product-kit-native.test.mjs
```

Actual PostgreSQL17.12 local disposable database, Node24.24.0,
TypeScript7.0.2. Initial live both wires 2/2 PASS, artifact hashes, fresh
offline install, actual service init/seed/bind/ready, create/replay,
read/review/replay, SQL one row REVIEWED and two journal keys. Initial
source-only checkpoint db95b530f6dbf5d7f633914e7133f6760e0459ef;
raw SHA256 b8121e7e09aae1ec871c95381bc340e8f75d901e84938a971113da2f85a2b2de.

Final exact harness blob a273498c546b133cb8d267a8d71b74674158f99f
adds strict installed TypeScript compile of actual generated binding and
both consumer scripts, then stops and starts a fresh service process.
New installed SDK client reads persisted REVIEWED state and replays both
same keys successfully without extra rows/journal keys. Both wires use
their actual ID representation (decimal string "1", safe number 1) and
all physical SQL results match. **2/2 PASS, 0 skips/fail, 7.46s** raw SHA256
a5b9cbf697cfd7c06c37d550f4e02db2ef27c0f303461e933ed23565e933c287.
Every temporary consumer, development token/key directory and owned
schema removed; zero non-system schemas remain, residue SHA256
9a271f2a916b0b6ee6cecb2426f0b3206ef074578be55d9bc94f6f3fe3ab86aa.
No production services or accounts contacted.

Only manual harness and this evidence added. No required selector removed,
no public publishing, no claim that this debug artifact is signed or
release-profile. Current exact package/native rerun and Python separately
remain needed.
