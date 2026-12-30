# Shared identity create correctness — old main layout
2026-12-29. Exact 129 scoped blobs on candidate 54797e7d868b0c00b8a90e59af781b4c52d0ba41 matched, baseline restored only exact original semantic checker. Same narrow existing required-field correction as the formal module layout. Existing valid generated Id/Uuid and explicit shared primary-key foreign keys preserve facts and actual stored rows; explicit external database default exemption unchanged.

Actual isolated PostgreSQL17.12 and cached Rust1.98.1: baseline 2/4, two failures with compiler false acceptance, real raw SQLSTATE23502, ordinary effect/direct bundle WIRE.BAD_VALUE and verified atomic rollback with zero changed/generated/profile rows. Valid explicit numeric and UUID shared identities on both wires already succeed. Corrected 4/4 including 20 omission patterns across five forms, native both-wire created IDs and previously legitimate omitted generated IDs; related tests 9/9 total (visibility, previous nullable assignment, UUID). Formal separately native9/9 and semantic9/9.

Original standalone dependency lock retained (offline aws-lc-rs unavailable during previous setup); actual scoped resolved registry tuples from exact root product lock match by version/source/checksum; no pinned full RC or other adapter claims.

Raw libfile_c5eeeebfb0a08191bab16e70309441bc SHA256 1d52908d8140b2c02ab50ffb3758031505b160228c817199ff908fcc9840419b.
