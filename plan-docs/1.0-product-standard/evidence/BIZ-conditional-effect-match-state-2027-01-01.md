# Conditional effect matching state: actual compatibility baseline

Current product: linked f53e1c2fc0fefe4f1333fd83abd73886788bec4b,
tree 8b3a478eaea14c1eb6f1cb4a4d9fc12222e9cc70, CLI SHA256
dd7ddb2efa00e9055409bc977b0415c45d934ff61148ad19e878f23d125a4597.
Exact current SDK checkout 7a3011fc9e466db6f0774168d86f9f5b0c3bd714,
tree ca6106efb67f8b5af4f29a150277f23fc2dee65b; no intervening Rust change.
Manual diagnostic source blob 661ebe267f648a8d8cac47313cce1819f8ffd7f0.

Actual command:
`node --test --test-concurrency=1 product/tests/manual/ordinary-conditional-effect-match-state-baseline.test.mjs`
on disposable managed PG17.12 UTF8, Node24.24.0/Python3.12.16, real generated
TS/Python clients, both ID wire modes. 2/2 PASS as observation (not fulfillment
of the earlier broad pre-state description), 0 fail/cancel/skip/todo, 2.069s,
zero non-system/non-public schema residue and PG stopped.

Two ordinary Batch parents initially lane1, active=true, points3/4.
A transition updates active=false, lane2, points1, and conditionally
`update many Sample maxRows 4 when this.active = true where batch = this.id and lane = this.lane { score = score + this.points }`.
The observed final scores are:

| row | before | if pre-match | actual post-match |
|---|---:|---:|---:|
| lane1 parent1 | 5 | 8 | 5 |
| lane2 parent1 | 6 | 6 | 9 |
| lane1 parent2 | 10 | 14 | 10 |
| lane2 parent2 | 11 | 11 | 15 |

Lane3 unchanged. Both actual transition receipts accepted, two journal keys;
same-key replay leaves SQL unchanged. Thus guarded eligibility/pre-state RHS
work, but dynamic match reads updated parent lane. Earlier SDK.md description
of pre-transition targets and values is broader than the observed behavior.
This diagnostic does not infer authorization/other adapter behavior and does
not silently change it.

Native log SHA256 4ce138c1722e18c90823cf2fbc52c8243818f250c534e1f5901fba9159e79d59.
Private retained receipt archive SHA256
8c25dae3e848e5091eb29b03bd6bb91c28042ddaccaddd158db8b1c122b22436.

See the [pending compatibility decision](../../decisions/BIZ-conditional-effect-match-state-2027-01-01.md).
No product, public grammar, fingerprint, permission, or default change.
