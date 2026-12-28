# D2 isolated type-check feasibility (non-normative)

These are neutral standalone prototype inputs, not generated SDK output, public API, runtime tests or approved syntax. Use the already available TypeScript 7.0.2 and mypy 2.4.0 tools offline:

- `tsc --strict --exactOptionalPropertyTypes --noEmit patch.ts` — 7 accepted, 6 expected excluded.
- `mypy --strict --warn-unused-ignores --no-incremental --cache-dir=/dev/null patch.py` — 7 accepted, 6 expected excluded.
- `tsc --strict --noEmit sibling.ts` accepts explicitly undefined optional siblings; with `--exactOptionalPropertyTypes` it rejects them.
- Python 3.9 syntax checked through the Python 3.12 AST grammar only; actual Python 3.9 runtime unverified.

The independent agent reconstructed the final inputs after temporary cleanup and reran them with the same results. Receipt local diagnostic path normalized only; original receipt SHA256 bc3a3dd831cbd0224332b0dab9d0a5d18971b1f0aa1bbee2a3626a80187bae2b. Static structural variables can still include extra fields; existing runtime validation remains authoritative. New projection identity, generated size growth, unchanged default canonical hashes, installed package behavior and live backend verification remain separate work.
