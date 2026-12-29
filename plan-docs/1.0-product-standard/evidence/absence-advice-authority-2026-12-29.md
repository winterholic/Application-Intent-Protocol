# Actual compiler/advisory absence polarity parity — 2026-12-29

Base purification stage cf9c1aecd6c334f67c7af9e436b0b49ebc2d7628; candidate b0c5d892bbe7bcd45969e490d2fb67cbc577a8d7. Exact old and candidate isolation/checker blob SHA verified; existing Definition closure from the actual prototype-free 176-file reconstruction reused. Isolated two-member test manifest excludes unrelated dev dependencies, locks existing serde_json 1.0.157 and sha2 0.10.9, Rust 1.98.1 offline. No DB, provider, pinned full RC or new public semantics claimed.

- Baseline real new test FAILED (exit 101): 13 advisory anchors versus 7 authoritative markers, first form A; actual candidate 2/2 including legacy absence policy.
- Independently printed existing execution digest/expected markers in temporary diagnostic-only test for A, ETs, EPy, HTs, HPy; both baseline and candidate actual pass and all 5 exact outputs identical, digest cb60920297df440f582bb31adea1969a2dc23eeed8b2e84182589498a020b5c1. Original asserted test restored, rustfmt on new test only, final 2/2 actual pass. New test blob 9d0284fc17d9599076ce716b3ed4a171c3edf54c. No change to isolation mark implementation or its callsites.
- Raw code/logs/diagnostic proof: private Library libfile_3fd62f1f8278819189997cdfd087617b SHA256 6f799112a44244e5ffc390f6e22e96d5735f381016930e235bc37587e0edd4b6.
- Scope only existing optional dev advice; ARCH and full release gate remain unchanged. Integrated atop disjoint Python stream receipt 56d738b06fa76d4bf52e7c8a85d876aa22bcd76b.
