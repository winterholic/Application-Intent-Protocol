# Bounded native multipart file ingress — 2027-01-02

Exact separately verified candidate `57508accc0ea2e2fe5cf0eac58be838017d5dc98`, tree `d367948aa2480584d9dc85a659c4ddebab9e0766`; parent verified installed-delivery main `a4ea32e1467da66bf362ce1bf6ab28340915ede2`. Final integration adds only docs. Source excludes the separate new reportFilter DSL candidate pending deliberate decision.

Native browser FormData optional default-off ingress on existing managed file put. Strict bounded two-part bucket/file parser preserves exact binary bytes, rejects ambiguous/bad boundaries, duplicate/extra/control/path/media/size limits, and maps into existing canonical managed payload. Existing JSON upload, larger object streaming, auth/fence/tenant/bucket exposure, idempotency, scanner/quarantine/pending/quota/restart and cleanup remain authoritative. This is bounded buffered upload, not a claim of arbitrary streaming or full HTTP-05 completion. No new provider or storage authority.

Exact pinned locked Rust CLI incremental actual PASS30.58s, SHA256 `a59538ae1071d98060cdb5a22c66e244603c5e39cabdd51d60c022a40398bd80`, archive `libfile_585b7669252081919e331ea03f3980eb` SHA `a45b973479d503b112d57ae090c393ec88e083f2f693bfe85c34cb972d1de4bf`, raw `libfile_dce2cef9c7288191a58cd0af3d7c7c22`, exit0 `libfile_554a8f06b2148191a484091a482a905a`. Exact actual focused4/4 PASS:
- Managed native HTTP/disposable PostgreSQL 1/1 `libfile_72f60a14e3f881919dccbcaaeb07c16f`, exit0 `libfile_2ccad54ca104819181548440da7cc63b`. Includes existing JSON, auth/contract, byte receipt, malformed/size/bucket policy, idempotency mismatch, scanner/quota/restart/default-off and shutdown.
- Parser2/2 `libfile_069561284a048191bc0590708c566ae7`, exit0 `libfile_93d07485dfb48191b188c3653feced68`; service config1/1 `libfile_04a1daf0c2f48191a9944ce0b066af55`, exit0 `libfile_0de13fa3619881919751fa5e3b08c4d2`.
- Owned PostgreSQL residue0 `libfile_ed98734c24088191a0f207f80121aac6`, clean stop `libfile_201832bb6b108191853857ef05387938`.

Initial combined test fixture compile E0433 preserved; corrected only to public worker Lang enum in two test lines; no product code or assertions altered. Native fixture is explicitly synthetic trusted profile, no job submitted/no worker executed; supported Auto verification remains separate NOT_PROVEN. No sandbox downgrade, production DB/storage, live MySQL parity or release claim.

HTTP-05/FILE-01 IN_PROGRESS, no new DONE, canonical 103 unchanged. **RELEASE_BLOCKED**, general typed streaming/provider and supported host/RC gates pending.
