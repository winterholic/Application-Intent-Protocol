# RC-01 current required repository tooling and scripts subsets

Exact source main 982ea450d4589fc9cbf59846145f39874231afce, tree
5873703ba18f011d1bef0cf2fbda2dcc59e84cc5 (actual local staged source tree
equal). These are the two existing required Verify repository discovery
lanes, not a fresh full Verify or RC run. Runtime source 3ea2ce2a5d10b3d727be3a8b7c8a6f767d9bcc14,
tree 33f5ef6b14f226fdc52be4d18b8332e5fd02b97b, immutable linked SHA256
75881d9ba63104c2d810f580f8d2ce3b8fbc4ee04edf1f35985bcdd590ef0514.
Subsequent main changes up to this exact source are test/docs/tooling only.
No new Cargo compile, hosted dispatch or official release.

## Required repository tooling regression stage

`PYTHONDONTWRITEBYTECODE=1 python3 -W error::ResourceWarning -m unittest
discover -s tools -p 'test_*.py'` actual **103 discovered, 102 passed, 1
existing skip, no failures** (3.387s). Verbose repeat 103/102/1, 3.638s.
Original raw SHA256 c6ca71970bf2d6878e7b982796a32f074d138ed0ed5b7880b83b3c332260ffd6;
verbose ee14297abb5831d01c1e2a425792fd6aa52644c531ecf430dde7fcca76cf3973.

The single retained historical Infisical inventory regeneration test
`RegenerationTests.test_inventory_regenerates_identically` skipped because
the configured pinned upstream backend source checkout is absent. This
test compares the exact historical upstream revision SHA and full inventory
JSON, not just generic scanner mechanics. A neutral repository inventory
cannot prove that historical equality. No upstream clone/copy or substitute
was performed, no selector removed; exact historical regeneration remains
NOT_RUN and CLEAN-03 is not complete.

## Required repository script regression stage

Using the existing script test's `CARGO_TARGET_DIR` override, a private
temporary target directory contains `debug/aip` pointing to the immutable
actual linked runtime above, not a stub. `AIP_REQUIRE_REAL_CLI=1` turns
missing runtime into failure. Installed jsonschema 4.26.0. Actual command:

```sh
AIP_REQUIRE_REAL_CLI=1 PYTHONDONTWRITEBYTECODE=1 python3 -W error::ResourceWarning -m unittest discover -s scripts -p 'test_*.py' -v
```

**56/56 PASS, zero fail/skip (21.843s)**, raw SHA256
e575394d8e6a5a2abf1a18b17037a813853e32fe8ff915d12260f3d3a3ed6d78.
Actual CLI OpenAPI contract/fingerprint and request schema comparison (49
input cases, four generated SDK fingerprints, two lexical controls),
nullable Bool/Enum 5 cases, existing durable operation refusal. Additional
offline schema vs SDK Decimal 67,944 and UUID/bounded-list 8,032 cases;
142 registry schema pairs validated (not route reachability). Actual
local change-impact, release evidence admission, packaging distribution
and exact proof rules also pass.

Full G1–G9, Worker/provider/host matrices, prior published release upgrade
and hosted manual workflows remain separate required proof. The historical
upstream regeneration skip and known other gate blockers are not masked.
