# Generated identity in create candidate: baseline reproduction only

Source: c9cdf87c99d4e2836e9b9789e3e053fa64e0174c

- Existing `spec/definition-syntax.md` says create allow is a condition on the new row. It does not promise gapless sequence allocation, nor explicitly authorize evaluating managed generated IDs before authorization. The inspected product SUPPORT/LIMITS/APP-MANIFEST and grammar make no gapless-ID promise; this is scoped source review, not a universal proof.
- Compiler compares same-target Id and Ref and normalizes `this.id` to the empty this-path. Comparing a nonnullable generated identity to null is deliberately rejected and is not used here.
- PostgreSQL create builds candidate v from supplied values plus omitted non-id typed NULLs; omitted id isn't projected. Identity-reading allow therefore refers to a missing candidate column. Adopted external identity and database defaults have separate post-insert authorization logic; do not modify it in this investigation.
- Existing generated_row_id uses nextval(pg_get_serial_sequence(...)) for numeric identities and new_row_uuid for UUID; currently called only when existing sealing/generate_ids conditions hold. Reserving a numeric identity before authorization would consume sequence values even if the entire transaction rolls back. Do not change that timing, permissions, policy or scope without review. Explicit supplied identities must remain unchanged.
- Test-only candidate includes existing compiler facts, positive and refused ordinary Folder creation in disposable PostgreSQL across numeric/UUID and SafeNumber/DecimalString. Tests expected to reproduce SQLSTATE42703 and retain no refused rows. Actual child execution NOT_RUN. No product source modification or RC status change.
