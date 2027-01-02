# Operator-approved compatibility client selection — 2027-01-02

Exact linked scoped candidate `c73cdcfd8e5a32e949bc484d31549cfed3c9051c`, tree `471470e530cfd9513a5e5687bf27f9580c9db8e1` based on verified 344f536; current main differs only by the grouped native evidence and map. Locked CLI build 23.42s, SHA256 `9ffaf8ee78db8929fda215ab41e900d75363275ca2dc2ee6f08d7b2a0227d8c1` (libfile_7e546ce488f88191ae42749686634c7f). No default SDK generator output or public authority changes.

Explicit offline `compat-client-selection` derives the exact existing TS/Python client arguments from the supplied approved manifest, exact local and server definition pins, expected peer and explicit supplied server marker digest. It does not create/approve a manifest, infer an external mapped digest, serve compatibility admission, or disclose source/other peers. Shared pure manifest validation kept the server anchoring and startup order exactly, including actual preflight before declared pair checks; actual runtime admission still required. Independent review corrected narrow extensions scope (TS read-only generation, Python read-only catalog fingerprint and actual existing constructor). Client-only bounds reject rather than truncate.

Actual focused 17/17, zero fail/skip:
- New two-wire client selection (including narrow scope) and retained inspect/catalog 6/6 with installed constructor inputs: libfile_ba8e934ae28c8191a4003b61ee10ee77, exit0 libfile_dda4b24af8c48191b81632592c0790f3.
- Retained manifest/admission 9/9, exact selected Rust tests, no failures: libfile_45eeec2435d4819194aec4dc22dcc1bb, exit0 libfile_43aad64b0fa48191a8b1561674afa882.
- Existing native adjacent definitions both directions and decimal/safe 2/2 with true stock transactions/replay on owned PG, prior native fixture source imports retained: libfile_c0981f5dbc9881919b8bcac7cece9c07, exit0 libfile_4969e83054188191b1e0fe42fb804b5d, residue0 libfile_8e2241da9cd08191b0c1d75b817634b5, clean stop libfile_1e35c3426780819181172b01aa978620.

SDK-04 IN_PROGRESS; no new DONE, no new external auth or production deployment, no hosted RC. **RELEASE_BLOCKED**.
