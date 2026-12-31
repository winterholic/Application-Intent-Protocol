# DX-01 installed Python + TypeScript relocated current debug kit cross-language proof

Bounded local deployed debug artifact and independently installed SDK
verification, not release-profile/published distribution, full DX-01,
external provider, Worker or RC proof.

Exact artifact source 3a6dd6285f95873cc130b597c3dd1237dfaf2c0d tree
47e23f52996fdee09f58e6c06e219f5dd6b2e6ff, same verified current
package9/9 artifact and 494/494 source checksums. Immutable bundled
runtime SHA256 52b852f717d2c67e4b36b4578f9708a66d383ef85d71d9608a93018a294db423,
npm tar b837ba32475d5e259af25becd74840ea0c27b9f5d70c46727489c71bc6ddfde7.
Separate verified existing local wheel
`application_intent_protocol_sdk-1.0.0-py3-none-any.whl` SHA256
5d753f991d629ab370367ab376f30b3fbd99aea96c67999828934d208f39fa0c;
independently checked all seven `aip_sdk/` members equal exact current
`product/python` source bytes. The debug product kit itself does not ship
the wheel; it is a separate explicit artifact.

The existing manual relocated kit test has a strictly explicit optional
extension: set both `AIP_PRODUCT_PYTHON` (verified interpreter) and
`AIP_PRODUCT_PYTHON_WHEEL` (verified local wheel), retaining the existing
kit/TypeScript/approved local test DSN requirements. Missing either half
of that pair produces an explicit refusal before any database setup; no
implicit installed SDK or source import fallback. No mandatory wildcard
or verification selector change.

Exact manual fixture source blob f80673d1ab38f0ddd75403decaf29faa530e5b77
(source-only checkpoint a6874f7a11d33c619734b3ef243f6faa5b51d767, tree
4051ae1b7a33c161f7d395d7df92989358cf3524). Actual ordinary live kit
creates a new venv per wire, offline no-index/no-dependency wheel install,
generated Python binding from the relocated executable, verifies Python
module resolution under that new venv with no source fallback. Real
installed generated Python read, replays the existing TS create/review
keys, creates and reviews a second record using its own keys. A second
fresh service restart and new installed TS client replays the Python
keys. Strict TypeScript7.0.2 checks both original and cross-language
consumer scripts with actual installed package. Physical independent SQL
after Python and after second restart: exactly two REVIEWED records,
Optical/Thermal labels, ID1/ID2, exactly four journal keys. Decimal wire
identities remain strings and safe wire numeric.

Actual PostgreSQL17.12 fresh disposable local database, Node24.24.0,
official CPython3.9.25 and current Python3.12.16:
- Genuine Python3.12 fresh installed venvs **2/2 PASS** both wires, no
  failures/skips, 26.35s. Raw SHA256
  6c9824b1987db24c554cb27694dcdafbbab5c771aa76b0bbe196c71860ffa72d.
- Genuine Python3.9 fresh installed venvs **2/2 PASS** both wires, no
  failures/skips, 23.01s. Raw SHA256
  1b64824f895ad764ee8fb7a9b81aa864892b93339d448958abdb032c308a9b43.
- Retained default TS-only path without Python options **2/2 PASS**, no
  failures/skips, 15.20s. Actual previous single REVIEWED row/two journal
  keys and strict TS/restart behavior retained. Raw SHA256
  28e3027380769d43094f4919e4c290516e0d711a1b7d00a2ef682b46b6330ea7.
- Deliberately incomplete optional pair refused before database access
  with explicit existing manual argument assertion. All three disposable
  database runs stopped with zero non-system schemas; residue hash each
  9a271f2a916b0b6ee6cecb2426f0b3206ef074578be55d9bc94f6f3fe3ab86aa.
  Relocated kit, venv, development identity and consumer temp directories
  cleaned. No temporary key/token retained.

This is a real local bidirectional installed cross-language replay proof,
not a Python wheel publication or strict pyright gate resolution. Actual
separate existing Python support evidence remains. No new product,
binding grammar, server policy or mandatory verification scope changed.
Full Worker/provider/host/previous release and RC gates remain open.
