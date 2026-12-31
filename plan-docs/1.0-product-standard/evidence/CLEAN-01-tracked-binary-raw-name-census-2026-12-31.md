# CLEAN-01 tracked binary raw-byte name census (2026-12-31)

Bounded continuation of [the exact tracked text/path inventory](CLEAN-01-current-tracked-content-inventory-legacy-guide-2026-12-31.md), not a product purification completion claim. The original scan at `1a376ff95ad17de0ad9221ff5006e4d6e614539e` tracked 4,576 blobs and explicitly left 62 binary contents unscanned. Current exact source `2e3b1a2bfd5470e5a96690c1dbe617b1b6abeef4` tree `6d3c48e1bbab4057ed353b872501bfbdb1f94c31` has 4,595 tracked blobs. This specific receipt addresses the existing 62 binary paths only, not a fresh exhaustive scan of the additional paths.

Actual read-only raw scan at `f71a40b16a9189c12969ce7baa95c5901974c24f` (4,593 paths) loaded each named Git blob through `git cat-file blob`, verified the Git blob hash independently using SHA1(`blob <size>\0` + raw bytes), compared all 62 identities against the original source, and ran format prefix/signature checks and literal byte matching for the five authorized project names only (`FaceReview`, `Ariari`, `Merrivoo`, `FlaskBB`, `Infisical`, case-insensitive ASCII and UTF-16LE/BE). The latest current source independently rechecked **62/62 unchanged exact hashes**, no missing path. No execution, decoding, OCR, network lookup, extraction or external sharing of the binary assets occurred.

| Format | Count | Signature matched |
|---|---:|---:|
| PNG | 14 | 14 |
| JPEG | 14 | 14 |
| WebP | 8 | 8 |
| GIF | 7 | 7 |
| PDF | 5 | 5 |
| EOT | 3 | 3 |
| TTF | 3 | 3 |
| WOFF | 2 | 2 |
| WOFF2 | 2 | 2 |
| DER | 2 | 2 |
| ICO | 1 | 1 |
| OTF | 1 | 1 |
| Total | 62 | 62 |

Actual scanned raw bytes 3,055,110; no raw literal match for any of the five names (0/62 files). Format-prefix checks establish plausible file types only, not actual successful decoding, safety, document validity, certificate ownership or asset provenance. Four additional archived-looking `.pdf` suffix paths were already classified as text in the original audit, not new binary omissions. No image/metadata content, embedded source, compressed PDF/font strings, non-ASCII case variants, split/encoded strings, semantic/visual project identity, author/rights or licensing is established by this scan. The previous semantic/ownership and retained legacy ABI gaps remain.

Package boundary: exact previous actual debug product-kit source checksum inventory (3a6dd628, 494/494 source inputs) has **0/62** intersection with these paths; SHA256 of its source manifest `514ac00036a25a67bfe9fdfe5c2301108e995a93843130aba8f83af280b50cda`. Current product package explicit registries `product/tools/package.mjs` and `product/tools/embedded-inputs.mjs` likewise have no matching binary path, and recursive source selection extension allowlist does not admit these suffixes. This is historical actual product-kit inventory plus current static registry boundary only, not a current regenerated package, complete app-package closure or release claim.

Private durable path/blob hash/size/signature/hit receipt (no raw content) `libfile_6c928245650881919d6c12180b346bff`, SHA256 `18450cf212eb8f2ccab07297ce03cbe9b02efc6876ed8cc1bf5c1bb00380dcec`. Public documentation intentionally does not enumerate sensitive historical asset paths. No tracked binary or product source changed, no mandatory selector changed; CLEAN-01 remains IN_PROGRESS and canonical acceptance states unchanged.
