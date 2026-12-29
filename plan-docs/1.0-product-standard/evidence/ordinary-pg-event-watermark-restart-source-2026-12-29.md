# Independent ordinary PostgreSQL watermark / restart fixture — source candidate, not native acceptance

Base cba82bcadd01fbc111219e31090e92e560eab442; test source 8770d4d3f67f7637e97195b88a6a3a06b6f907b3, tree ea900aac7de2a34f88fd681d924c0c56f5a89650. Legacy crosswalk unread-cutoff/resume family remains unclosed until actual candidate execution and accepted equivalence; no required gate/old selector removed. Existing event_resume.rs covers live reconnect and retention within one service, existing execution/tests/events.rs covers store transactions and replay/expiry, and existing MySQL ordinary watermark is a separate ignored live worker test. Neither establishes this new PostgreSQL caller-owned checkpoint proof across a stopped and newly started transport and separate SDK processes. No historical app fixture copied; no change to event API or ownership/policy.

Independent calibration domain, one Instrument and declared calibration_updates stream. Real native test intends: ordinary atomic business state + event store publish_in, two bounded page pulls across service stop/restart with reopened DB connection (actual client checkpoint files and fresh TS/Python processes), duplicate existing key retains cursor/head, normal empty page retains cursor, actual retention overtakes saved old cursor; explicit expired refusal leaves cursor file unchanged; head before state reread followed by committed event during resync; event is still delivered rather than skipped; further event and stable stored head and retained suffix. This does not assert server-side unread state, actual process/power failure recovery, exactly-once downstream effects, real managed worker production/execution, MySQL, or full RC. Worker module exists for the real transport's configured worker prerequisite only. Store publish is the actual PostgreSQL adapter API and SQL business rows are written inside the same caller transaction, not worker enqueue. SafeNumber ID wire only (event cursors remain decimal strings).

**Actual local smoke only:** Node v24.24.0 --check on both .mjs, Python 3.12 ast.parse consumer.py. Both fresh SDK drivers executed 28 total actions against a synthetic local bounded HTTP peer, 56 observed loopback routes (head/read/state, saved cursor continuity, explicit expiry and resync controls). Actual SDK source closure matched exact stage 18 TypeScript files and 7 Python files (below). No real service/store in synthetic smoke; no native restart evidence. Native Rust compilation, formatting, AIP DSL check and PostgreSQL test **NOT_RUN**: no cargo/rustc/rustfmt on this environment PATH and only ~196MB available in /tmp. Exact linked CLI not used.

Next actual command, run with dedicated disposable configured PG test environment as existing workspace tests require (AIP_TEST_DATABASE_URL / explicit non-default run-owned server, strict test-db support; Node/Python available):

```
cargo test --offline --locked -p aip-transport --test ordinary_event_watermark -- --test-threads=1
```

The transport crate dev-dependency enables its existing `test-db` feature and `aip-test-support/strict-db`; no additional external provider feature required, no worker enqueue execution. Actual service uses the public existing listen_with_infrastructure and awaited Server::shutdown, declaration and native descriptor builders, existing durable principal fixture verification on isolated DB. Actual result yet NOT_RUN. Existing mandatory watermark/legacy gates remain unchanged.

## Exact added paths
- `crates/aip-transport/tests/fixtures/ordinary-event-watermark/calibration.aip` 59bd95288cad6f0c5efbf8731d561bdbf6fb6603
- `crates/aip-transport/tests/fixtures/ordinary-event-watermark/calibration.mjs` 8f0f41215ef3880cdfaf42336776dcd8422b0808
- `crates/aip-transport/tests/fixtures/ordinary-event-watermark/consumer.mjs` 0240e59fcf593b16faab0977443ac2a02f5cc3a6
- `crates/aip-transport/tests/fixtures/ordinary-event-watermark/consumer.py` 3bae233589133fe2a9da898e4dd825bb26effd55
- `crates/aip-transport/tests/ordinary_event_watermark.rs` c5e656d0e9de73eb3c205f3dc706e54b9db5bdfa

## Current native prerequisite paths (base pin)
- `Cargo.lock` 18aaaa480f535fe761a44c281e45a5aff6431ffb
- `Cargo.toml` 923607ac96843e5b8db86c11d8060e2113a0393b
- `crates/aip-cli/tests/mysql_ordinary_event_watermark.rs` 32734d76fa015893d720d971f096f61b39856275
- `crates/aip-definition/src/lib.rs` b75527a081a9e80c8c417b78db838d7d71c702c6
- `crates/aip-definition/src/sema.rs` f958d63f5070fa9d128afadbaf26df22fba42103
- `crates/aip-execution/src/events.rs` 97b49cd8808aa1d332eb5cea3d89c05e4493e8ba
- `crates/aip-execution/tests/events.rs` cdb740d4a463ccb51bf6b2fa63974c0a189f88b7
- `crates/aip-migrate/src/lib.rs` c27ab04c1514b7cbf75283ab245e67e3bc653bcf
- `crates/aip-read/src/sqlgen.rs` 5f0a0b47b7895f44341136c0313e05cd7b9cdb62
- `crates/aip-sdk-gen/src/lib.rs` 0b9499cf7e8b03db8286933584a31e423cea44c6
- `crates/aip-test-support/src/lib.rs` 352f34fa32ecebe2523f2bb6dd12284ea5d6b6ab
- `crates/aip-transport/Cargo.toml` 12d1239715f1857705fa5d6eb050c0bf0c8f62ad
- `crates/aip-transport/src/auth.rs` 92a4ef1565b460956b9ce943183be5e1ea8eca15
- `crates/aip-transport/src/durable.rs` a0b60451bc5ef821fc7b60db671867749dcaf8f1
- `crates/aip-transport/src/lib.rs` cf73e845a190b4e78e2fab29470eaaa569a7d1f5
- `crates/aip-transport/src/server.rs` 930b9c75a96b4a226919517b5e096e691ae4cf79
- `crates/aip-transport/tests/event_resume.rs` cac546e4bdcdc7cf9b5c1ad69721d85d99f8d291

## Exact source-local SDK closure validated by local synthetic smoke
- `crates/aip-transport/client/jobs.ts` 2f5c1909b64e13a771987121c217484fdf08ec09
- `crates/aip-transport/client/query-websocket.ts` 624a443203d4eee09606ccabb45af0ab6c1617a8
- `crates/aip-transport/client/declarations.ts` 6c719337d8725a2f97ded66d02229da80fc0d171
- `crates/aip-transport/client/request-id.ts` 31fba15d2cd807ab966100088c7a400469b3c4a5
- `crates/aip-transport/client/rag.ts` 5661a9cfc333fd19ece91cabac08553665423093
- `crates/aip-transport/client/typed.ts` cca8f7f49b41dc9b3b020614b732ec252704af58
- `crates/aip-transport/client/infrastructure.ts` cc06e8d6fe8978dd6f9cb2b54ee708fd3330e910
- `crates/aip-transport/client/privacy.ts` 96c55caa1c7193fec9652345b504f9693f23b8d4
- `crates/aip-transport/client/json-validation.ts` 6e93bb35f6530756fe202bbe5abd6b6e86804d93
- `crates/aip-transport/client/transport.ts` bfa206907f4e1093036adb666a73ed18d72db822
- `crates/aip-transport/client/websocket.ts` 319f3cb9e23d996af2ac42a8e61509ab76824d81
- `crates/aip-sdk-gen/sdk/generic.ts` b51c8cd954d39412cda083273a4bcde23f652d77
- `crates/aip-sdk-gen/sdk/cache.ts` 235d9ee37ee57fae2835fe0c40cfa34e022f122c
- `crates/aip-contract/src/lib.rs` e9da9e7e081b053be7c0c485bd9c85a01269cf32
- `product/sdk/index.ts` a4aeb082ff39e93d74640916e7bf6977d22dd791
- `product/sdk/compatibility.ts` d4e6d92995e1720598dfd83dd81d17b61f69fc06
- `product/sdk/version.ts` 68e04a486b30b34c7dbd2abe925ee77a715e6eff
- `product/sdk/README.md` b14f6d549cb5b0bcc5aa274e8996ebef7f5d901a
- `product/python/aip_sdk/__init__.py` b879ebfeea15014c6ff787df00ba89ea433cd882
- `product/python/aip_sdk/_event_ws.py` 359656b5e815141d81b936ba1d2cb141cedb9483
- `product/python/aip_sdk/_infrastructure.py` d27d7c9c8c2c6c883380255e994399f9f3133e6e
- `product/python/aip_sdk/_operation_stream.py` 1dc76c6c1b93cfb9b282f6ec10adb3c506928abb
- `product/python/aip_sdk/_read_sse.py` 29bf6fad84ca9145b5e4d2ca0444985d31a8bdb2
- `product/python/aip_sdk/_read_ws.py` b36227ef14a22417fef31cc505baaf014be78931
- `product/python/aip_sdk/py.typed` 1242d43277017748bbbf3d0a104ec4cf78245822
