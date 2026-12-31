# CLEAN-01/04 current tracked reference inventory and legacy guide boundary

Exact audited main 1a376ff95ad17de0ad9221ff5006e4d6e614539e,
tree 046aca3a61e0471009ae25fc8d4fb6f3a1ffa429. Existing read-only
`tools/repository_inventory.py` on that pinned Git tree; only the five
literal labels specified by the project owner (three personal projects and
two upstream ports), case-folded, max text scan 16 MiB per blob. No
external checkout, matching source text, credential values or Git history
rewrite. Path/line inventory is retained privately. Literal matching is
not semantic dependence analysis: alternate spellings, unnamed derived
capabilities and binary embedded content remain possible.

Actual frozen inventory: 4,576 tracked blobs, 952 matched unique paths;
692 path matches, 708 text matches; 244 path-only, 260 text-only,
448 both. 62 binary contents not scanned (29 porting, 31 product,
2 historical spikes); no size/non-UTF limit refusal. These are unscanned,
not clean. No license or entire cleanup claim. Raw path/line inventory
SHA256 369cdd79a8be966348f23758a26b3de8c73cd3fdb116c82dd58d95313b131525.

| Actual path ownership grouping | Matched files |
| --- | ---: |
| Historical/source-specific porting trees | 584 |
| Plan docs incl. historical evidence | 177 |
| Product | 90 |
| Crates | 33 |
| Docs | 21 |
| Historical spikes | 20 |
| Formal engine | 6 |
| Tooling | 6 |
| Required GitHub workflows | 5 |
| Other top-level/examples/conformance/scripts | 10 |
| Total | **952** |

Product90 includes 83 test paths (63 fixture paths), six documentation
files and one provider module docstring. No literal label match in
product SDK implementation. Source/package inventory is a different
denominator: compare the actual verified debug package3a6's 494 source
SHA256 entries against the exact current Git blobs: **494/494 identical**,
zero mismatch. Fourteen package input paths intersect literal inventory
(eight crate files including CLI manifest test declarations, six formal
engine files); all fourteen text-only, zero binary-unscanned in the 494
input set. Local source classification identifies the literal occurrences
in those source files as test fixtures/test-only modules or comments;
CLI manifest references are test lane declarations. This does not prove
that runtime is free of unnamed legacy capability semantics, and does
not imply removal of old required test/source inputs.

Active unresolved categories: historical required upstream ORM/native/UI
and Worker lanes; personal-project fixture/golden paths and their specific
assertions; old compatibility tests and tooling; distinct historical
release/support evidence; binary contents and license review; and
legacy Mongo/Redis capability semantics which must not be silently
renamed, generalized or have existing policy widened. Ordinary generic
framework docs should distinguish these, not present historical
application-derived capability names as a general provider-independent
1.0 API.

## Actual docs ownership change

Exact source-only docs candidate local 8a26bcd369f69510b7835d81e797ec913e32c741,
tree 29f7a4165af31b81499c13c9c374d094cc9c7970, two paths.
Move existing 20-line legacy Mongo/Redis configuration and exact
capability/TLS/write/retry reference from the generic managed execution
guide into `product/LEGACY-MONGO-REDIS-CAPABILITIES.md`. The legacy block
is byte-identical (7,120 bytes SHA256
1a7b133665ecf25bf9b37f3c967d5c3142250bbcfe42a7635efcb8feaca35f1e),
existing surrounding guide bytes unchanged. The main guide retains an
explicit link and limitation of optional legacy compatibility, separates
ordinary business operations and does not claim general provider support.
Original SUPPORT and RELEASE-GATE statements and all source/runtime,
authorization and required workflow gates retained.

Actual source-only candidate inventory 4,577 blobs, 952 matches and 62
unscanned binaries: exactly one matched path leaves the generic guide,
exactly one matching path enters the retained legacy reference, all
remaining matching entries including line numbers identical. Global count
does not fall because exact compatibility documentation is intentionally
preserved; active generic guide is clean of these five literal labels.
Raw candidate path/line inventory SHA256
27bc5ce70fea566ef4482b5e8297200e59f0bf307409958e15a53fa71da7723e.
Later evidence document excluded from this two-path inventory comparison.

Actual documentation verification with the immutable current equivalent
linked fast binary SHA256
52b852f717d2c67e4b36b4578f9708a66d383ef85d71d9608a93018a294db423:
initial doc suite 12/13 with a real ENOENT from missing required CLI
target layout; corrected only test environment using its supported
CARGO_TARGET_DIR and exact CLI. Actual combined
`node --test product/tests/doc-drift.test.mjs product/tests/doc-aip-examples.test.mjs`
**13/13 PASS**, 15 complete real CLI examples and two explicitly
documented fragments, link/anchor/path, command flags and diagnostic
table checks. Actual generated feature catalog check current.
Initial raw c2b76def097d75b00af801c06b675e50cb4f03b1698c15115a4a8325f7f35075,
final raw 3aea99a99b7a053d7970b05d6359f70cbfedbe46fc0aca734464686a08c8a0ba,
feature check 5275f2230d7035cc72e3ead3f2779db81f9046d50c1109dedf7637cf5dd1e80b.
Private retained path/line-only inventory and actual doc log archive
SHA256 aa80a7ac6ddf6f4ae623b7965fb8765896278de63c12e1350d46a188904a4648.

No runtime, policy, capability naming, public support expansion, gate
retirement, historical deletion or official release. CLEAN-01/04 and
remaining acceptance are partial, full RC remains open.
