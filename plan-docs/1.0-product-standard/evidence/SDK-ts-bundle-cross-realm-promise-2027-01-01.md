# TypeScript typed bundle builder: native Promise across JavaScript realms (2027-01-01)

Baseline main `e913a0be8c27ec4820677cfb5f002e4d3d1c0d37` tree `d1d6a98c1773bdda800380067eb92539aae02469`; exact product and test checkpoint `d3dd680b73594ee2b35e3ceaf387bc5f850c7440` tree `c5f164c925ffb5ac8f57a21d473686ac57ab60d3`.

The existing typed bundle builder's synchronous callback contract refuses an asynchronous callback before sending any prefix of its operations. A genuine native Promise from a different JS realm (for example, a callback created by a browser iframe) does not satisfy the current realm's instanceof Promise test. Therefore an ordinary foreign async callback with a synchronous create prefix was dispatched as if it were complete. Correct the existing check using the Promise intrinsic for the additional realm case, observing rejection without reading arbitrary return-object then properties or adopting general thenables. Existing local Promise handling, valid synchronous return behavior, same-builder handles, raw bundle, request format, server authority and bindings unchanged. This does not extend the callback API to asynchronous builders.

Actual verification:

- Current main's TypeScript SDK source is byte-identical to `41d8e7c03217f95337a63baf87a2242bf9691203` (git diff product/sdk exit 0). Its previously independently built actual installed npm tar SHA256 `b1b4403d43db0dfdd6de2e049068f5fdc85f41507531b0f46ed1fc42e90cdbc3` is the baseline. Neutral scripted Item create, local callback async refuses without transport both wires; foreign native async wrongly resolves true with one session and one apply, both wire modes. Local synchronous callback legitimate.
- Pinned TypeScript 7.0.2 actual package build and offline npm installation completed; candidate tar SHA256 `e0d5b74113e0069d9241c4d77ce92348754da4002def3803bfa1e023c7e63ba8`. Member comparison across all 37 files: only package/product/sdk/transport/typed.js changed; declarations, all other output, package API unchanged.
- Actual source required infrastructure regression file **54/54 PASS** (the initial partial archive omitted the signed-receipt fixture, 53/54 before restoring the exact existing fixture; no product/test change for that case, both logs retained). Focused four builder tests 4/4. Existing required infrastructure test selection in tools/verify.sh is unchanged.
- Same four original-plus-new builder tests against actual installed npm candidate **4/4 PASS**, baseline **3/4 PASS** with new cross-realm regression failing because expected refusal is missing. Actual cases include local and foreign async callbacks, foreign immediate refusal (including no external observation), a pending callback resumed after rejection which sees the closed builder, no transport/pending entry from async prefixes, foreign synchronous callback, arbitrary synchronous return with then getter unaccessed, exact valid raw bundle request, existing same-builder references and per-operation request snapshots. Both decimal-string-v13 and safe-number-v13.
- Same installed neutral baseline probe now refuses both native realm async callbacks with CLIENT.PROTOCOL_ERROR and no session/apply, valid sync still sends session/apply. Node 24.24.0 actual separate VM realm, scripted local transport only; not a native SQL, hosted browser, complete RC, or independent owner release measurement. No Rust/CLI build or changes to public output/default fingerprint.

Acceptance: existing SDK authoring safety/consistency improvement, preventing an incomplete bundle from being dispatched without additional application-written checks; async builders remain unsupported, no new UX0–UX5 or SDK-01 completion claim. Mandatory pyright private-use known failures unaffected.

Raw receipt hashes:
- `baseline.log`: `ba1ca3f96d7c3a5f381b2b7951109fb5d609e1587458244cc221a65f25690246`
- `source-focused.log`: `fe0580e162b7e052f57de8e482cde99c40e7c576d173ca5ea009f5fb0c6dc17a`
- `source-initial-missing-fixture.log`: `a097b99e2134acc6573ddd24626ac255530948c7463e5eb60879596d11637f98`
- `source-all.log`: `403307d7ce8e1baad13123f66df6b243304d781330b505d1d6c81fa0b0d14437`
- `compiled-diff.log`: `a1d0801d8081e2a20e1af8a0ebc1962ea2cf3db78d7b5090ab1069d01e0b58de`
- `installed-current.log`: `05d033f2e3fdad9b4f6b0ae8f888bc750068e07dd1f9154802c12a0b76c0fc5a`
- `installed-candidate-test.log`: `ea61d1e0332a66da0b975e837612b62ac3a7f8982b960f99ca3029091632c950`
- `installed-owner-test.log`: `6a438cd940f8fd44fc1ffb176d2fceb802f468cbbb943013eaf39fe3a146f43f`
