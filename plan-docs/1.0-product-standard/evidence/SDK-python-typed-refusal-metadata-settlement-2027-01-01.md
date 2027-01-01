# SDK — typed Python write refusal metadata and definitive settlement (2027-01-01)

Scope: SDK-02 existing generated typed write receipt expectations, pre-settlement failure validation. No status metadata policy change, dynamic/default compatibility change, generated-client ABI, request, server authority or release change.

## Actual mismatch

Owner main `41d8e7c03217f95337a63baf87a2242bf9691203`, tree `0019678e9337d55ea137e3d08fafcfdb1eccad73`. Current installed Python wheel SHA256 `fc8b33d14b5fc245719e28135385b3ffb4f0a38870db170ce86337ced9c31c9f` and TypeScript tar SHA256 `b1b4403d43db0dfdd6de2e049068f5fdc85f41507531b0f46ed1fc42e90cdbc3`. Existing real generated ordinary Time-create sidecar from current linked CLI `293265b2974b976e7c7068ebaa92d2cf6fbaaeb3f0e802f7f622ee2f46debf8d` (source `83ac6a775871aacfbae690a59e2283c29356ae92`, tree `ca15aa1f5276e8be8804a6371562682ca7a15195`, same generator). Generated neutral ordinary Publication binding as retained in preceding status proof, decimal fingerprint `ca10ebdaffe81b74fd329a4fd881978f4775c6013546e375c93f3b41a7f2806f`, safe `eadb655b9996bba1a0f9404852298d846ec7670f732fb0872f67bcd3a7e0495f`.

Actual local TCP fixture presented syntactically valid WIRE.BAD_VALUE with malformed optional metadata: numeric msg, string replayed, null recovered. Each prior Python generated typed call on actual Python3.12.16 and3.9.25, both ID wires (12 observations), settled immediately after one request, clearing its pending key. Existing TypeScript typed helper (6 observations both wires) refused identical malformed receipt, preserving WriteUnsettled and key with explicit one-attempt budget. No database/commit claim is inferred from that synthetic response.

## Correction

Only when the existing typed write receipt expectation is already present, check the same optional failure metadata shape as typed TypeScript: msg is string if present; replayed and recovered are booleans if present. Existing WIRE code syntax check remains. Malformed refusal is not definitive and follows existing retry budget/typed receipt expectation retention. It never clears the original key. Valid business/platform/future refusal remains definitive; positive recovered typed receipt still validates its original type. Historical dynamic/default paths with no receipt expectation, observational status metadata behavior, status settlement boundary, wire diagnostics and all generated code remain unchanged. No additional private/public helper import or protocol.

Exact source/test checkpoint `a7c1c910702941b4097c6147dd116f0f6185030e`, tree `f83c56dcf27dd73a96deb14d7ec82f43c48fca65`. Existing required test module retained. Actual Python wheel SHA256 `0ffd6d8cc065f6fe4c1118dad716096f62b3152511d2dff29c62ca98d4c177c5`. Exact previous/candidate wheel12 member paths equal; only aip_sdk/__init__.py and dist-info RECORD changed.

## Actual verification

- Permanent real loopback source focused2/2 PASS, 10 malformed subcases across already-supported typed create/upsert/write-extension helpers and both ID wire forms; three same-key malformed attempts retained pending, fourth definitive valid typed success through retry_pending. Valid future/ordinary refusal settle; historical dynamic malformed receipt behavior intentionally retained. Prior installed targeted suite fails10 subcases each interpreter (positive/dynamic controls pass). Corrected installed complete PythonSdkTest, RequestIdTest, TransportBoundaryTest, RetryMetadataTest and ExtensionAndTokenTest **168/168 PASS each** on Python3.12.16 and3.9.25. Zero skip/fail. Pinned mypy2.4.0 strict six SDK files PASS.
- Actual current previously generated ordinary Time-create sidecar with corrected installed Python wheel: both wires × three malformed fields × two interpreters **12/12** actual real TCP observations. Same-key three attempts → WriteUnsettled; observational status returns existing metadata shape and does not settle; fourth apply resolves typed ID, valid future refusal on separate legitimate key settles. Exactly4 apply +1 status for pending request, identical body/key. Existing TS installed generated reference both wires × three fields **6/6**, explicit one-attempt budget then same-key recovery (2 apply +1 status); same valid future control. No TypeScript source or package change; no new generator bytes, no native server malformed-receipt injection.
- No Cargo, full RC, release or public compatibility change. Previously observed mandatory pyright four existing failures remain explicit; not rerun for the implementation-only Python correction.

| Actual receipt | SHA256 |
|---|---|
| baseline-312/39.log | 43b71fdb8aba312f5e55efafcc0966a913bbfef53222ac161f1663d600158dd2 |
| baseline-ts.log | a5baf2ea4d3737c025a7319fa028b4a8021015b60d4dca01455e7d2997786193 |
| candidate-ts.log | c70eee5104ce6e75b75ac182442d1fd4dc8d8655eca65ab9f100f0fdda1297d2 |
| source-focused.log | b5c7c22e1085a7eb6acb97ba3005bfd041e110e96901f9186361ad206403f473 |
| permanent-baseline-312.log | c84029dcd5075e5b6f138666d52498c1a8a19783d3053c1ba2de04898279469c |
| permanent-baseline-39.log | e109c031fcd179a4ea0e29be8d8b32ec203ca2e28829cdd4105061917dad4de5 |
| final-full-312.log | 300ef3eb5413d4e361333869d6a6c9818e8e862ae4bba292e2d39eabf1e8cb08 |
| final-full-39.log | 69df428334af64901d3a276c81df401b9afbd049ebc9a61fe50328ca7c49098d |
| strict-source.log | ab35ee42183d4d6d3ba483825ab037d18a5a15622d03be01d82220b1564851ff |
| candidate-generated-312/39.log | 3036f15f62d3ea3d3feb50930dbbdf1a39fc0e77c4eb4a1fc5aff38cba827436 |
| wheel-member-diff.log | 9e8adb0744efc0ffd9a892aef174156b518937e0de4a32f7320e9d68a771508b |
| wheel-build.log | 2bd1e699105efbcc04de8fa095ac4b1bc45353e6e9387744e996f9148b69d65b |

Raw receipts, generated fixture and installed candidate artifact privately retained. RELEASE_BLOCKED and acceptance rows unchanged.
