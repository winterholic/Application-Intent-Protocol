# SDK-01 / DX-01 local aggregate request envelope admission (2027-01-01)

Scope: existing opt-in local aggregate request helper only (not the normal generated binding, generic SDK, public catalog, server admission, or an SDK pairing change).

## Baseline and change

Actual generated neutral ordinary aggregate-authoring fixture, both decimal-string-v13/safe-number-v13 wires, current installed TypeScript npm SDK and Python wheel on 3.12.16/3.9.25 reproduced the following:

- A misspelled root option (limti) was silently discarded and a successful count dispatched in all six language/wire/version observations.
- The Python helper returned raw KeyError for a missing aggregate key and raw AttributeError for a nonobject in both modes and both Python versions.
- Calling the integer helper with an already-exposed Decimal aggregate made Python dispatch the request and refuse only the incompatible result. TypeScript generic already refuses the wrong result group before I/O.
- The existing TypeScript SDK encoder refuses an own nonenumerable toJSON getter/function without invoking it. Old generated local helper delegated either shape to a structural client instead; actual SDK refused with zero HTTP and zero getter calls. The local helper now matches the existing encoder before delegation; inert nonenumerable metadata remains admitted as before.

The explicit local sidecar's generated request types already restrict root keys and output-group aggregate literals. New local validators admit exact native root objects, required aggregate and existing declared result-group literals derived from the same declaration enumeration; no new authority or filter/input policy. Optional input/filter omission, explicit existing None/undefined, empty eligible caller filter and actual wire payload are retained. No arbitrary getter/hook invoked. TypeScript returns a rejected Promise with WIRE.BAD_VALUE, Python raises existing public AipError with WIRE.BAD_VALUE. The generic/default API's historical behavior is unchanged. No new private SDK import or pairing requirement.

Baseline source before scope: 61dda602ca5caec21d1bd1614c99dfa71583fa9b (tree 73aa1910a74cb6ce14bee418997622cae7adca79). Actual baseline older codegen linked CLI 293265b2974b976e7c7068ebaa92d2cf6fbaaeb3f0e802f7f622ee2f46debf8d; generated source unchanged from that build. Actual old/new permanent regression borrowed existing neutral definition, not an unexecuted fixture.

## Exact build and verification

- Current source parent 7aef9629dc189147f98bfa51ad4e3cd60ea72765, exact candidate fa42114b3a1dd52f80a13a9aa222fbc66d73ef26 tree 83f6336e21a3a6c73794001836882b92b73f749e. Current main c4f79cfd4f19010e1f6ac187262e82c58a6be735, no product engine/crates/Cargo/SDK/aggregate-test delta from candidate parent. Exact candidate two source/test blobs, other current paths preserved.
- Actual pinned Rust/Cargo 1.101.0, cargo fmt --all -- --check PASS, cargo build --locked --offline -p aip-cli --bin aip -j 1 PASS in 1m58s (CARGO_PROFILE_DEV_DEBUG=0, CARGO_INCREMENTAL=0). Linked SHA256 4ebc4b17e28f929ea9e29834950417ae83854b9c8641237773fe3bc8406205cd, actual build log e737c4f2cd51b688ed308e0e96a91d174ce419692a7c71308f7f2d4d8bd543c7, fmt log empty SHA e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855. Exact binary/build provenance separately recoverable.
- Existing installed TypeScript npm tar SHA256 e0d5b74113e0069d9241c4d77ce92348754da4002def3803bfa1e023c7e63ba8; Python wheel SHA256 8a2468f5daf910f2570a6867f8ac86a219ba3019624bd1f4a520820b93d362eb. Neither SDK source changed for this generator correction. Actual pinned TS7.0.2 and mypy2.4.0. Actual full aggregate-sidecar.test.mjs 15/15 PASS each Python3.12 and3.9 at low priority, zero fail/skip; actual generated new focused2/2 PASS each; old linked generator permanent new2/2 FAIL as expected. Existing type-positive/negative, generated binding-pair fingerprints, output conflicts, integer/Decimal response constraints retained. Actual installed scripted ordinary requests use identical wire payload, invalid envelope never delegates or dispatches; actual structural adapter hook test, omitted/None/undefined and eligible empty filters; dynamic generic behavior unchanged.
- Initial extracted-template static check found redundant Python cast, corrected before the actual candidate link (template preflight only, not generated evidence). Initial full run pre-priority adjustment interrupted; restarted at nice19, actual full runs above passed. Node24.24.0. No native DB, MySQL, full RC, hosted gate, official publication or checklist completion claim.

- Full sequential actual corpus comparison at nice19, 182 existing pinned definitions x two ID wires x fifteen modes = **5,460/5,460**. **5,384 byte-identical, 76 intentional opt-in-only differences (38 TS + 38 Python)**. All five catalogs (including aggregate/write local catalog), normal TS/Python/read-only TS and existing write/window/compose sidecar modes remain exact: 4,732/4,732. For the two aggregate sidecar modes, 652/728 are identical and 76/728 have only the new envelope validator, explicit result-group names and preflight invocation, already public AipError import when previously absent, and delegation using admitted name. The comparator independently derives group membership from prior generated typed literals and normalizes only those expected new code lines; every other source byte must match. Across all 5,460, status/stdout/stderr exact, including previous refusals. Canonical pins unchanged; no default binding or fingerprint drift, no generated output blessed or rewritten.
- Exact prior full-source baseline executable e4e52cea8b205733cfffb2bc7ea037571f4a277d0e48e2ea24d449c7fd325684 source 4701a7fe tree ddf024410ed536b10985183a3b83a1452590da58. Current production Rust difference before candidate was only cfg(test) service/definition replacements, independently reviewed. Current candidate's generation difference only local sidecar source. Actual comparator script c7d05f088625aa6e6934e3e77b6ba7df95fab8be72bcc8387d448971a6cd5b67; actual full per-mode receipt 67b0da7c06a537da8a2561add13aba25177da2435ec0b04bbe5005aee17edc1d; actual summary 7ee0597dc9816fb4cd628b5c2e510e05d0544f0491edf6fe7da2cb625bd4daaf. All 182 pinned source inputs exact unchanged current source.

Acceptance boundary: improves local authoring feedback, rejects ordinary root typo/wrong local helper before any network call without requiring app-authored validators. Valid omission/partial behavior retained. UX0–UX5 and full SDK-01/DX-01 remain open; no status upgrade or new server permission/expressiveness claim. Four existing mandatory generated private-use pyright failures remain a separate compatibility decision (not rerun here). Full RC and owner release remain outstanding.

Raw receipt hashes:
- `actual-focused-312.log`: `9d2db919d708943a690bd3c6ebc1918f437ed3daa8134c71cfb49827ff3f1f91`
- `actual-focused-39.log`: `07d04fe8e8946c691bf799a6d7ab57f29c7d6db6ec6d5391fed9df7e89adbdd9`
- `actual-full-312.log`: `a9ea9181642ec42fb5df32fa1f4db8ef9dfd0f6e51d2226a97c73853b4654100`
- `actual-full-39.log`: `a94ce682a74f2bda263c3be094f56b5d86436d68bb7e40605132d9a6cf5ebcf2`
- `actual-corpus-comparator.log`: `7ee0597dc9816fb4cd628b5c2e510e05d0544f0491edf6fe7da2cb625bd4daaf`
- `actual-corpus-comparator.jsonl`: `67b0da7c06a537da8a2561add13aba25177da2435ec0b04bbe5005aee17edc1d`
- `new-permanent-old-compiler.log`: `1e650e48683d95654ce8a9a19c5907968dc60296d9b3ae5d45ba066cac51c782`
- `template-py-initial.log`: `4ded98507549033ef804525e3f7664e12696d72308c9a723965a0d8ab63e1cbe`
- `template-py.log`: `5d4b6d285b77932e3d08212c3b4974d0a803f98ec60408ac6ccf6a063fa6c19e`
- `template-ts.log`: `e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855`
- `decimal/hook-baseline.log`: `7c1baef146fb61e7077d5e8f8e89f4e8a8c38f78ce3b2843d00257fe88ef2339`
- `safe/hook-baseline.log`: `c89a7c88e356b78283a7ac3da2e8e9292bf621b66f368fc6e6db745fc8b9763c`
