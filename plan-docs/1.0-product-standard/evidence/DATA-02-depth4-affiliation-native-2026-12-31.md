# DATA-02 / DATA-03: ordinary depth-four affiliation projection

Targeted proof, not whole DATA-02/DATA-03 acceptance. Existing PostgreSQL
ordinary forward traversal grammar unchanged; reverse nested and MySQL
deep traversal refusal unchanged. No new authorization, runtime, public
contract, SDK implementation or migration behavior changed.

Exact main at start 5c2ec5dd3f5c0ca1813e1fb67a078ebaa9bcef1e tree
7cb7601248c5c6b7d947b02d0ee53022792a53e7. Actual identical product runtime
from linked 0431fb033baf7454426bebe60f9a45af0b5e29d1 tree
12289d8261f628a6509ea60ad5400a3e463f0092 SHA256
aff6faf0a9ff6621220c19b9bc0b8e1439cfa116b03adf2af7d74e1f12003ee1
(Rust1.101 pinned, previously built actual). Native PostgreSQL17.12 disposable
test DB only. Existing generated TS/Python, decimal and safe ID wires.

Fixture initial 4492eb581fa37c4da35568381c48d20197c36607 tree
1c469664bec1f492f0573b0a46468770217ebe7e, source blob
6dc93b6df98a1c9440fa4f510753217d6b5912f1. Initial actual 4/4,
6.333s; zero residue, native log SHA256
dc32d0e0004818b3b08b5b6a66b16abe497943dd62e6e01869f861c80e273d63.
Strengthened exact fixture 18d865ceb5900299e2c2639384809dba74ea416d
tree e77928ef6b988d6d449b624cfa5efa3fcc166744, blob
f8d6f3f251594228463cbbd17c1ec393f2c68176. No product changes. It adds
intermediate nullable reference mutation and precision/scale in adopted
business schema observation, retaining all prior assertions.

Final actual `node --test --test-concurrency=1 product/tests/ordinary-depth4-affiliation-native.test.mjs`:
**4/4 pass, 0 fail/skip, 7.118s** (managed/adopted x decimal/safe).
Seven ordinary Route rows, root keyset paging on mixed priority/id,
three forward edges with physical nullable reference at each level, a leaf
Date and independent per-station Decimal sum/nullable mean. Empty versus
all-null sources preserved zero total and null mean. Both generated SDKs
normalized only their existing ID wire representation and independently
walked every page against one actual PostgreSQL SQL-oracle query.

Ordinary source Sample mutation changes exact total 4.01 -> 7.01, mean
2.01 -> 3.51. A warmed same-client cached root page invalidates after leaf
aggregate source mutation and both references to the shared leaf see equal
updated values. An ordinary intermediate Depot mutation changes an actual
null Station reference to a preexisting Station without altering a root
row: warmed page invalidates again and both SDKs/keyset walks agree with
the recomputed oracle; exactly two accepted idempotency journal rows.
Adopted source names unique/fixture-owned, introspection + plan + provision
with zero planned business DDL, physical nullable foreign keys, exact
numeric(6,2), Date and source schema observations before/after equal.

Fresh isolated PG stopped, 0 residual non-system schemas. Raw log hashes:
final native 32d3f97253a5953a310f0ece9916d4e342a11e9397d36c542b8e1f4b1ae128c7;
residue 9a271f2a916b0b6ee6cecb2426f0b3206ef074578be55d9bc94f6f3fe3ab86aa;
server a74f093df664f8338dc75956822923975a7cb68bdf7ce202c75272651fe9e8db.
Workflow selector additive; no previous required tests removed. Current
full RC, MySQL deep support, reverse deep support and full DATA standard
completion are not claimed.
