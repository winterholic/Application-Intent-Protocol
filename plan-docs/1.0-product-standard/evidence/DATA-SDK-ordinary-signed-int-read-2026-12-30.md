# Ordinary stored signed Int reads and window projection — 2026-12-30

DATA-02 / DATA-03 / SDK-02 increment. Existing PostgreSQL signed bigint storage and wire JSON number semantics, **not a new Int64 wire or a new public type**. No provider expansion, release gate, schema, authorization, request or TS safe-number policy change.

## Reproduction

`DEF.ADVISORY_INT_JS_PRECISION` states that PostgreSQL stores signed int64, Python ordinary reads retain the integer, and typed JS refuses numbers outside ±(2^53−1). Actual native prior linked product source 05a47ec + report correction (SHA256 55df32c51ae3e547f15891031abd61457f4f21fbdc9721b192696cf620bba68c) and exact unchanged SDK signed-read source on main 861c41e reproduced 0/2 in both ID wires. Independent PostgreSQL SQL text oracle and dynamic Python read returned exact native ints including +9223372036854775807, nullable unbounded −9223372036854775808, ±2^53 and safe values. Generated Python ordinary and window projection helpers refused the same actual data with CLIENT.PROTOCOL_ERROR (operation scalar bound reused). Existing typed TS correctly refused unsafe JS numbers. The counter fixture is independently authored, not a port of any project. An initial fixture used a full minimum as an explicit range literal, refused DEF.LEX_NUMBER_RANGE; use supported −9223372036854775807..9223372036854775807 and unbounded nullable storage for minimum. Initial window order by Id refused existing supported order rules; use declared stored Int order. Neither existing grammar changes.

## Narrow correction

- Private Python generator adds `storedInt` and any already-declared Int field range only for directly stored exposed Int fields, not computed/aggregate fields. Shared public descriptors, TS generator/runtime, canonical public fingerprint, schema, wire, input validation and global operation scalar validation unchanged.
- Python read-only scalar accepts exact native int within signed i64 and declared bounds with unchanged nullability; generic operation/aggregate errors and ID wire remain unchanged. Window private validation dispatches only actual selected stored fields to the existing read-domain validator (including Time); computed rank/window sum retains the operation result domain, keys and native JSON shape checks. Existing Date/Time/report behavior unchanged. Regenerate the binding using the same release CLI to obtain private metadata; fingerprint remains the same.
- New fixture is independent, no external provider or app server. Existing semantic CI adds its native verification; no existing lane removed.

## Actual verification

Base f422ac03e1514b7b764e33124f9695a095219f59; exact current full product CLI build with patched Rust generator:
`cargo build --locked --offline -p aip-cli`, Rust1.98.1, 2m13s PASS, SHA256 b3b5567442a0169ec26d1368aae6767dba276bb349b0e418d993dc490dc7df05. This includes current event/storage identity architecture source. Not the pinned1.101 toolchain or a full RC. Node24.24.0, Python3.12.16, disposable dedicated loopback PostgreSQL17.12.

```sh
node --experimental-strip-types --test --test-concurrency=1 product/tests/ordinary-counter-int8-native.test.mjs product/tests/ordinary-report-utc-boundary-native.test.mjs product/tests/ordinary-observation-keyset-native.test.mjs
```
6/6 PASS, 88.1s: both wire modes of each test. New signed fixture exact ordinary rows and projected rank / cumulative Decimal sum (including −9241386435364257790, beyond signed64) against independent SQL oracle, visible actor only, TS unsafe ordinary/window refusal, TS safe projection success, Python generated and dynamic exact native int, nullable min/max, 50 decimal/49 safe malformed-output controls (wrong range, >i64, bool, float, string, null, ID wire, computed rank/sum, operation output) refused. Synthetic negative checks exercise consumer validation only; not native server attacks. Dedicated schemas and test server cleaned/stopped.

Focused actual `cargo test --locked --offline --manifest-path spikes/spike-v5-sdk/Cargo.toml --test window_codegen --test canonical_golden --test language_compat_golden --test legacy_fingerprint_golden --no-fail-fast` initially 10/10 PASS (6 focused including prior Time and snapshot, 4 unblessed prior corpus). New corpus pin generated canonically, retained old corpus verified independently; see final pin receipt below.

Actual full linked candidate generated both Counter fingerprints unchanged (decimal 2671b4b99b894e859a76fe9840f1550880ca0d017c97fb8be53a692db952b1f6; safe 43a975bef879066b80ee8c32bcf8a00ecbe5f8b819326b105fc15dff9ad0f686) vs prior linked baseline. TS modules byte-identical both wires; independent no-stored-Int UTC report TS/Python actual modules byte-identical both wires. Python Counter delta: private import, read/window descriptor metadata and two-line stored projection dispatch, all public annotations unchanged. Initial generated strict mypy found list invariance in private helper annotation; changed to Sequence[str] while exact runtime list check retained. Final SDK source strict mypy2.4 (6 source files) + both actual generated Counter modules PASS. TypeScript strict/noEmit source and actual both generated Counter modules PASS. Four candidate generated Python modules Python3.9 grammar parse PASS (not actual Python3.9 interpreter).

`python3 -m unittest product.tests.python_sdk_test product.tests.python_sdk_read_rows_test product.tests.python_sdk_contract_test`, actual candidate CLI, cache offline, 177/177 PASS, 22.1s, no skips (includes clean package smoke). No native MySQL, Worker, provider or release acceptance claimed.

Independent corpus proof: actual current direct compiler produced precisely 164→165 entries in each canonical/language/legacy file, only new counter definition; every retained value identical. Exact new pins SHA1 canonical 4c108ba79982bd7859daa3aa1d6e0fbea229627e, language 105076b23146aa669c62cbd915d2538b8eee2e97, legacy e916820c07c71ffa4b454311affc50a1c2a6e3d7. Independent rebuilt current normal golden tests unblessed4/4 PASS, log SHA256 77d3d55527073b74271ec94d7fa39d6a13f52725f8f6f76731eaff7c505ff59c. No existing pin reblessed or modified.
