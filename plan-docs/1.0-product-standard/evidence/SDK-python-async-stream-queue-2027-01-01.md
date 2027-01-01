# SDK — serialized asynchronous operation stream reads (2027-01-01)

Scope: SDK-02 / ordinary SDK lifecycle, preserving the existing operation stream wire, public methods, generated ABI and server policy. Not a release or RC acceptance upgrade.

## Source and reproduced mismatch

Owner main `f53e1c2fc0fefe4f1333fd83abd73886788bec4b`, tree `8b3a478eaea14c1eb6f1cb4a4d9fc12222e9cc70`. Its prior SDK ownership correction is retained. The exact installed Python distribution (wheel SHA256 `59727dacb25e0b0ae9b6f08705ed1164d43ee286ad7e0c0fe0973dfb175cf7cf`) on real Python 3.12.16 and 3.9.25 produced raw `ValueError: generator already executing` when a second async read overlapped the first waiting for one genuine local HTTP stream. The deterministic transport gate reproduces the mismatch without external networking, with a single request. Both baseline probe logs have SHA256 `360c2340a2ffbbfd78940ab7e9d5e044d9fd8dc2e1bc0da584ffad05a3ee2997`. All four newly retained cases fail against that baseline on both interpreters (prematurely completed second task; logs below).

The existing TypeScript installed SDK queues concurrent next calls and returns the two ordered chunks and terminal outcome on one stream. Exact npm tar SHA256 `0af61c874b25f1ec43f7573822cf3c34164e6cacb11934d5942c48c3e840a496`, pinned TypeScript 7.0.2 build, Node24.24.0.

## Correction

Only the Python private asynchronous wrapper serializes iteration through a lazily created asyncio lock, records wrapper closure, and closes the underlying stream on either active or queued task cancellation. The closed fence is set before closing the transport; completion cannot yield a chunk after cancellation/close. No additional HTTP request, retry, public signature, server behavior, or generated source change. The initial candidate eagerly constructed the lock and passed 23/23 on 3.12 but failed 1/23 on 3.9 with no current event loop when admitting outside it; this was corrected by lazy construction on first iteration. The permanent tests exercise that admission, ordered reads, terminal result ownership, active cancellation, queued cancellation, and aclose interrupting actual blocked read. Existing tests are retained.

Exact final source/test checkpoint `9da510b692ff9f94d798a9e9098133ec60be4490`, tree `8754216666526cf1866ea5070b1f31b9f61ffabd`. The final independently built Python wheel SHA256 `cad064cad4fb08dea20d211d917bbab928ba1f691d79e526aaa1be3da7525d85` has the same member names as the baseline; only the private stream module and dist-info RECORD differ.

## Actual results (not inferred)

- Installed candidate operation stream suite: Python3.12.16 23/23 PASS, Python3.9.25 23/23 PASS, zero skip/failure. New cases all four FAIL on each exact old installed wheel.
- Pinned mypy 2.4.0 strict actual package six files: PASS.
- Installed TypeScript owner cache and stream receipt tests, with imports redirected only to the installed compiled SDK: 4/4 PASS. Separate installed actual queue probe PASS (one request).
- Exact owner linked CLI SHA256 `dd7ddb2efa00e9055409bc977b0415c45d934ff61148ad19e878f23d125a4597` reused for the unfiltered existing required generated Python type rejection gate with the candidate wheel, unchanged gate cases, pinned mypy 2.4.0 and pyright1.1.414, Node24.24.0/Python3.12.16, `AIP_REQUIRE_PYRIGHT=1`: **15 PASS, 4 FAIL, 0 skipped**. The same previously documented normal generated decimal/safe and standalone Decimal decimal/safe pyright failures remain (`reportPrivateUsage` on generated imports); no gate suppression or generated ABI change. Full RC remains NOT_RUN and RELEASE_BLOCKED.

| Actual raw receipt | SHA256 |
|---|---|
| permanent-baseline-312.log | 94341f7eb866a082d109e5475cc676e6f6a42c85e0cd8c705e8e17367e7249d4 |
| permanent-baseline-39.log | db1ee37c80ac8ef023aca8fb8641fdae42133f22633d2d537c2b7cdba4ac2164 |
| initial-candidate-python312-pass.log | dde70b079da5819284277cd20ff1b783b1e558cfe758db828df67fbb68bede70 |
| initial-candidate-python39-lock-init-fail.log | ed2ba0f7434a7401fc4f8ba9ea70936a0b75a000632f244c00e707e2fd8e00ab |
| final-full-312.log | d5c81146cfebe279ff54970cce74171d797e5b25f678fb6526770e8da3e4f234 |
| final-full-39.log | 90f0c178a08be57a773dc00e622e1f33d75ee258a93e9df09d308c593388da13 |
| final-strict-source.log | ab35ee42183d4d6d3ba483825ab037d18a5a15622d03be01d82220b1564851ff |
| installed-ts/owner-installed.log | 69fbe20a70cd4071addc9830fca592fa9aa24a4ef0c92efd17ba4a83c0ab53ab |
| installed-ts/queued.log | 661091583672d816a65a46a0e1f1e251bfad74b83d06cb90d1bdd48d91e7d605 |
| final-mandatory.log (nonzero existing gate) | bf1b0fe68b2f2f59af2ab821f0ba89334ef42a522f28de719dc8bb4415ce2d62 |

The raw tests, logs, and wheels are retained privately for recovery. This scoped receipt does not substitute independent full native, hosted RC, real provider, or compatibility releases.
