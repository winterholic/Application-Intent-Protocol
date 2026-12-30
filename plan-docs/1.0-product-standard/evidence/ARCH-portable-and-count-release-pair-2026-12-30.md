# Portable source gate and independent count-release correction (2026-12-30)

Scope: independent verification; no product source, policy, checklist status, public contract, release or golden corpus change.

## Exact portable Verify

The tracked-source snapshot at e9837821f6eb97d39d0d80f6adb5fc6b86e3b7d6 was reconstructed from an earlier exact Git archive and three exact connector blobs. All 4,343 tracked path modes and blob IDs were compared individually with zero mismatches; sorted source-manifest SHA-256 e93e0524f7764f594a5ff46ee32070b09e30040f226f7348dd392074a0781362. Actual command `PYTHONDONTWRITEBYTECODE=1 bash tools/verify.sh --portable` exited 0: Node 157/157, Python job-data 8/8, worker ABI/framing/lifecycle 16/16, total 181/181. Raw log SHA-256 27be3099057a64cba78e6c71fa507b204f68d41988dddef1ad50c97023706ffd.

All eight changed paths were then refreshed for 91aecc4215ab6aee98fa8013f87c2c540238e26f. The complete 4,347-file Git tree was independently recomputed from actual file modes/bytes and matched ebd39f960f49a897c21036472d5c57d3ed6872b6 exactly; sorted path/mode/blob manifest SHA-256 0db76100d6f97eae2116033c02848bae4d554e06737f060d1bb6503e328f6b9d. Actual same portable command exited 0 again, Node 157/157, Python 8/8 and worker 16/16 (181/181). Raw log SHA-256 71ddc413cb4e3427d45570b17a91faf01578d47b77fbbe5de06af9b63490f89c. Node 24.24, Python 3.12.16. This is actual portable Verify, not the full release gate or a hosted CI/Worker sandbox/alternate database claim. Later main changes are not included in these source-exact results.

The canonical 103-item queue was read, not inflated: 19 IN_PROGRESS, 81 BASELINE_REVIEW, 3 DONE; 70 P0 remain open at that observed snapshot. Full native Verify and RC remain separate.

## Correction to earlier count-only interpretation

The earlier diagnostic at 91ae declared `release count`, not `release count public`. Its recorded results [0,1,1,0] were real; the assumption that the declaration should return [2,2,2,2] was inconsistent with the existing documented contract (`spec/definition-syntax.md`, `product/SDK.md`). The original observation and source remain untouched here.

Actual independent paired synthetic diagnostic `product/tests/diagnostics/ordinary-count-release-pair.mjs` uses the same bounded aggregate and explicit opt-in public count side by side, with no provider/auth/row policy changes. All four Id/Uuid × decimal/safe cases passed against disposable local PostgreSQL 17, exact linked product CLI SHA-256 055cc81db83e6a75063b51f97cfbe3e21e36e4ce884da3a5a85296326323fafa. Independent stored total 2; in guest, first owner, second owner, unrelated order:

| Surface | Observed values |
| --- | --- |
| Default count | 0, 1, 1, 0 |
| Explicit public count | 2, 2, 2, 2 |
| Underlying private rows | 0, 1, 1, 0 |

Raw HTTP and generated TS SDK agreed for both counts and the underlying row result. Native receipt SHA-256 dc9e3dc131074a913697dabd666382caba626b70f22be014cc26f45ec2684f31; exact diagnostic bytes SHA-256 6e707cefe8cb18eec786e5182c20704710dd0f87a581696c0eb96735b7e1866c.

Independent small direct native compiler/plan proof against the coherent linked CLI definition/read artifacts verified default and explicit normalized aggregate facts differ only by the latter's `countScope: public`. Both decimal and safe plan generation for guest and owner passed: the default count applies the declared child visibility filter, the explicit aggregate counts the same parent-correlated population. Formal result SHA-256 995b2fdb1362605290c4ed8da83a98f11599f711554337486a364cb0b85077e6. This does not assert an independent physical RLS deployment or hidden-parent test. The other cleanup owner will separately rerun the full expedition equivalence and reconcile its earlier claim. No production policy or broadening proposed.

Full current-main linked RC, hosted CI, worker isolation and live alternate providers are NOT_RUN by this receipt.
