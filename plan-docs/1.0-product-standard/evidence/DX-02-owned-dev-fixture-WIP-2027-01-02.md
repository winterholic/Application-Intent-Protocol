# DX-02 owned local developer fixture — source checkpoint (2027-01-02)

Base 2a7f281f0d08713c512bfa8cb52665a43d6f3b90. Existing product smoke is a fixed starter scenario and expr-apps is a benchmark fixture harness; neither is a reusable ordinary app-developer native read/apply runner with owned disposable setup.

Implemented explicit tool-owned local PostgreSQL fixture lifecycle, existing compiler/CLI/development JWT binding and loopback HTTP protocol, strictly bounded unique-key fixture JSON and typed structured seed without arbitrary SQL input. Case result projection exactly compares selected response body data while withholding secrets/payloads. Fresh isolated cluster only, no external DB/server or inherited connection values, no production config/provider, no arbitrary path deletion. Exact process cleanup confirmation and failure report distinguish actual teardown.

New neutral app and two wire fixtures show one reproducible command instead of handwritten setup/cleanup. Existing portable verification selector is additive. The separate explicit native test requires actual matching CLI and PostgreSQL executables; no fallback to a DSN or false skip. Actual compile/native/portable execution **NOT_RUN** in this connector-only source package. No current release or DX-02 completion claim.
