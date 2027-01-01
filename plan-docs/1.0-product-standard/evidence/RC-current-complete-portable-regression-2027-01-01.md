# RC — current complete portable regression (2027-01-01)

Exact actual source `a16bc138cfe308dfa787d6193c8c2afdc8c029f3`, tree `abca041cd7642c6ad6f61d0546fe433daef5f4a1`, normal authorized shallow clone from main, clean before and after. Actual Node24.24.0, Python3.12.16. Existing `tools/verify.sh` blob `10d88d3c8699dbdcc8c30858e5be05b8d3754a7b`. No altered selectors, source overlays, package substitution, Cargo, PG or external service.

Actual complete canonical entrypoint: `TMPDIR=<disposable workspace> PYTHONDONTWRITEBYTECODE=1 bash tools/verify.sh --portable`. It ran all 50 designated Node selector files and all designated Python groups, with no name pattern, extra filters or alternate runner. The Python groups use the exact existing script-selected portable SDK class/modules rather than pretending all generated-binding/native tests ran.

| Group | Actual PASS | Fail / skip |
| --- | ---: | --- |
| Node (all50 files) | 579/579 | 0 fail, cancel, skip, todo |
| Python job-data discovery | 8/8 | 0 reported failures/skips |
| Python worker frame/lifecycle | 16/16 | 0 reported failures/skips |
| Python designated SDK/read-row modules | 234/234 | 0 reported failures/skips |
| **Total scoped portable** | **837/837** | **0** |

Actual Node runner duration 8075.845686ms; Python groups .004s,3.392s,6.041s. Overall script exit0 and exact final message “AIP portable verification passed (not the full release gate).” First complete run, no failed execution or retry.

Raw private evidence:
- Full portable log `libfile_e71057dab1748191912b0e9967985922`, SHA256 `853e061aa477fdbfe454c6be21a6471f7cc36dc78a02ae703aa9bacf777531bd`, 54,002 bytes.
- Exit0 `libfile_8edd1e3dab348191aa35b6171b7b1efc`, SHA256 `9a271f2a916b0b6ee6cecb2426f0b3206ef074578be55d9bc94f6f3fe3ab86aa`.
- Actual source/version pins `libfile_b439147a782c8191bbf7c6a4e195d0bd`, SHA256 `ce6232e9c7efe7b30d9aba04f20ed0c2375455966da32a3b01b36b230f76e8d8`; clone log `libfile_30f3fc7069148191aa730ccfc2b85cc7`.
- Post-run git status output was empty (actual SHA256 `e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855`); Library rejected only the zero-byte status file, so remaining nonempty raw outputs were uploaded successfully.

Current actual portable evidence strengthens regression coverage on combined source, including current grouped-report, author ledger and SDK receipts/ownership. It does not supersede earlier scoped package-boundary 88/88 and app package173/173 receipts, nor prove the full 23-step fast stage, generated-binding strict typing, CI Node26, PostgreSQL/MySQL, native Worker, historical external applications, hosted RC, published prior-release verification or official release. Those remain separately gated. No checklist status change, gate deletion, or release approval.
