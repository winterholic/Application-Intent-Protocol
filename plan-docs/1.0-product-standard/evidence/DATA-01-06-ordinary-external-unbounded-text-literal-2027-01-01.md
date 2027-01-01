# DATA-01 / DATA-06: ordinary legacy unbounded Text literal fidelity

Actual scoped defect and proposed narrow existing-domain correction. Preserve
legacy unbounded external adoption; do not broaden it or change fixed-width
CHAR, Json, default ownership, or authorization semantics.

## Exact baseline

Actual linked 293265b2974b976e7c7068ebaa92d2cf6fbaaeb3f0e802f7f622ee2f46debf8d,
source 83ac6a775871aacfbae690a59e2283c29356ae92 tree
ca15aa1f5276e8be8804a6371562682ca7a15195; current product Rust source
equivalent to b1cd4a8c98fd66af22ac8dbedd0f87f20ffa2397 tree
b3858313a0264316ed41016dfa8391a51efbfad4 (service test-only difference).
PG17.12 UTF8 local disposable, Node24.24.0 and Python3.12.16 source SDKs,
generated actual bindings both ID wires.

Initial bounded probe 97145b56354f9b479bdb58ef9d32b7e7239a1151,
private checkpoint 70e090182b1488c188a485a8b45003917807fb36, actual
managed 2/2 PASS, adopted 2/2 correct EXTERNAL_SCHEMA refusal (overall
probe 2 pass/2 fail because initial assumption was wrong). Existing guard
reports declared Text(1..12) maximum exceeds physical varchar(3);
no mutation or adoption apply. Zero residue. Native SHA
86cc306a16fe7f74e36ff46f95fcc02c5d0c021a7334175405b2d0961bb951bc.

Separate exact unbounded legacy probe 10f804aa71d3374a701ff65aa847504e8944b8b0,
private checkpoint bb772041577ff6e7e40e4faddbf32d0475bdbaa0 tree
63a1edbbb20796376b8abcb28ee19e205e099610, actual 4/4 observation managed/adopted
× decimal/safe, 13.880 s, zero residue; native SHA
7bc8f2ad69efb311c237e7a0bdaae6232286d4acb4a3e8b81b65214eddf7e3c3.
Both actual SDK writes settle but the adopted backend physically truncates
ordinary unbounded literal trailing spaces, despite full input accepted:
TS create "abc " stored "abc" (4→3 chars/bytes); generated Python patch
"a🧊b " stored "a🧊b" (4→3 characters, 7→6 UTF8 bytes).
Managed control preserves both full values; adopted same-key replay retains
the incorrect committed data. Direct nonspace overlength "abcd" raw patch
is WIRE.INTERNAL with SQLSTATE22001 and retry later; generated Python
WriteUnsettled remains pending. SQL/journal/audit show no mutation for the
nonspace physical error. Actual adoption businessDDL=[] and source structure
unchanged. Baseline passes observation of defect, not fidelity acceptance.

The exact source documents unbounded legacy physical compatibility in
physical_domain.rs. No mapping policy is changed. Combined original actual
raw archive SHA256
040d820488a7aed98de5ad8db17534825c09e4423ff7058c2e0bafd8f6c7a2db.

## First candidate: partial failure, not selected for integration

Source 73ee3866e3838e5547608ce62ffc326e98e7d888 tree
c84c58e94e90665faefdaf5bef9b80c96f03dc84 writer
70c92421fa02309caa1678b577f8d08a912f86d3.
Actual linked binary SHA256
514943e48edec84dc96513ec6bdeecef967c3c8a935b7575c03edb459d84e51b.
Native new cases 6/8 PASS, two failures in the adopted direct patch control
(nonspace overlength, both wires): PostgreSQL SQLSTATE22001 still occurs
before the materialized range predicate can prevent constant assignment
coercion. Direct create and Unicode trailing patch refusal, managed
controls and four deferred allow controls passed. Required retained six
native selectors 17/17 PASS, no skip/fail; zero residue, PG stopped.
New log SHA256 1967d001023692ed1870237e3cf6245734c6f0a8de7ad99a2af4ae2259760243,
retained abc7878a183ae916545005f2c3a80a37f024241f438517b3abb646a8fce6f0da,
server 24bb4baf259398ccc7eac04459243ab0f74b493f2464284a78f446f5c5d17ab9.
Raw archive d1ab57532eceb7f14c90c0310ce1103f9265642ed37afa7ab3968c100cd362be.

## Second private candidate scope

Source 4701a7feb7def3c2d567596d07fed3a8b0c89a8e tree
ddf024410ed536b10985183a3b83a1452590da58 writer
96b87cdd1689229616e7bb41523790c0dcd13f60. Unlike the first candidate,
qualifying direct patch literals are projected as raw values in the
existing materialized statement candidate CTE and assigned by its exact
row ID; the existing authorized/locked candidate selection, from/CAS
predicate, global invalidity gate and audit path are retained. Direct
create handling remains unchanged from the first candidate. No broad
database error mapping or public adoption/type/default policy change.
Actual Rust/Cargo1.101.0 locked offline CLI build PASS, incremental 1m38s;
binary SHA256 e4e52cea8b205733cfffb2bc7ea037571f4a277d0e48e2ea24d449c7fd325684,
build log 088ffccf2579c858e6e69d31d5e06c1236a85b9a913203945f9424d7a3276aa4.

## Actual second native result

Fresh disposable PostgreSQL17.12 UTF8 local, Node24.24.0 and Python3.12.16,
actual CLI and generated bindings, source SDKs. New
ordinary-external-unbounded-text-literal-native.test.mjs blob
5ae46c57cd7d855358b4e506fdfbc6cc5922c6d3, 8/8 PASS, zero skip/fail,
47.741s. Both ID wire modes, managed physical text and adopted physical
varchar(3). Exact Unicode length/bytes: valid "a🧊b" = 3/6; managed
unbounded "a🧊b " = 4/7. Adopted formerly silently truncated literals
now refuse on the qualifying visible direct create/patch path, including
nonspace overflow, using the existing definitive BAD_VALUE result.
Corrected same-key requests settle and only intended business rows,
audit and idempotency records persist; the ordinary unbounded physical
TEXT case remains lossless, nullable explicit null and empty values
preserved. Existing stale CAS and denied operations are unchanged.
No migration business DDL or fixed-width character mapping changes.

Deferred row-dependent/create-default controls: actual DB default 0
denies both overlength trailing candidates with no rows, journal or audit;
default 1 retains persisted-row denial of "abc ", while allowed "xyz "
is refused and rolled back as BAD_VALUE. Physical nonspace overflow before
post-insert allow still produces existing INTERNAL with no committed rows.
This remains a separate unresolved pre-authorization coercion boundary,
not a universal physical width or dynamic/internal write fix.

Retained six actual native files 17/17 PASS, zero skip/fail, 183.050s:
- ordinary-bounded-text-assignment-native.test.mjs
- ordinary-bounded-compose-copy-native.test.mjs
- ordinary-bounded-compose-authorization-native.test.mjs
- ordinary-managed-domain-composition-native.test.mjs
- ordinary-adopted-default-native.test.mjs
- ordinary-internal-default-composition-native.test.mjs

New/retained exit 0, exact namespace residue zero, clean server stop.
New native SHA256 24fdbca0509434d18c9673be1b10323fedddfd6bd9edf778ea8f970944b3f95c;
retained c5d60207446d8ade8a59586719b2f5910b0e25f05c0959874aff02bcd7a44093;
server 732a81a2123f5e3e54a70a0688f936bc472edba9aa234737dcdd2fb44999b1bf;
raw archive 375595ac0d8854c9fb291f76f95ad4e3bb52b5888b40d84e5aa961e5b34b446a.
One additive required SDK semantic E2E selector; no existing selector
removed. No fresh full hosted lane, MySQL, formal Cargo test-profile or
overall DATA/RC gate claimed. No canonical generator, ABI, grammar,
public authority or adoption policy changes; checklist unchanged.
