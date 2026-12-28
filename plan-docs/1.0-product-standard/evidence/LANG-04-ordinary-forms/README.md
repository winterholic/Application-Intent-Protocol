# LANG-04 ordinary authoring complexity audit — exploratory evidence

Pinned source review local `e3381e0bb39d0b7a60e8a4068a14614da9b88ac2` (tree `736b60cecbb6516be75e9c89d5595dbf47e7f2f8`); linked CLI SHA-256 `b1101ed08d7d30e2ed7b7055e83f3c828d5ea0d8fff6f83614f6e3b9dafcd76e`. This is a bounded authoring comparison, not a formal release or checklist completion.

Three newly authored fictional tasks: Tile list with color filter and id sort; KilnBatch read/filter and fixed cooling transition; Harvest grouped by variety/month with Decimal sum. Each intent is represented as independent DSL text and H data literal; E wrappers embed the same DSL. H TS/Python use the same indentation and quoted literal keys. No prior private app fixture was consulted. We used the public syntax card and CLI help; when the first E invocation lacked the required module import it returned DEF.WRONG_BINDING. The H mapping/host extraction source was consulted for wrapper/key names where the public guides did not supply a complete example. This is not a docs-only independent-agent trial.

Run `python replay.py /path/to/aip` from this directory. The final replay executed **15/15 check, 30/30 canonical diff, 60/60 binding generation commands**, both decimal and safe ID wire modes for diff/generation. All five forms per task share the execution digest, same legacy and canonical fingerprint in each wire mode (not across modes), no resource/contract changes reported, and emitted TS and Python binding bytes are identical within each task/wire/language. `receipt.json` pins each source, generated output and fingerprints. Direct complete internal facts serialization was not exported; equality is observed via the normalized execution digest and diff result. No DB, service, auth, installed clients, runtime report execution or actual productivity benchmark occurred.

## Physical authored text accounting

Count physical lines, nonblank lines and UTF-8 bytes including wrappers. No generated binding lines included. DSL packs each fields/budget block into one line; H is pretty-printed with one object key or array entry per line. These counts are formatting dependent, not a lower bound or speed measurement.

| Intent | Format | LOC | Nonblank | Bytes |
|---|---|---:|---:|---:|
| kiln | `aip` | 18 | 18 | 433 |
| kiln | `e.py` | 21 | 21 | 486 |
| kiln | `e.ts` | 21 | 21 | 495 |
| kiln | `h.py` | 53 | 53 | 952 |
| kiln | `h.ts` | 53 | 53 | 967 |
| orchard | `aip` | 14 | 14 | 383 |
| orchard | `e.py` | 17 | 17 | 436 |
| orchard | `e.ts` | 17 | 17 | 445 |
| orchard | `h.py` | 45 | 45 | 820 |
| orchard | `h.ts` | 45 | 45 | 835 |
| tiles | `aip` | 12 | 12 | 286 |
| tiles | `e.py` | 15 | 15 | 339 |
| tiles | `e.ts` | 15 | 15 | 348 |
| tiles | `h.py` | 38 | 38 | 645 |
| tiles | `h.ts` | 38 | 38 | 660 |

All three share one actor declaration and explicit data types, read row selector, select/filter/sort, four required read budget knobs. Kiln adds from/to/allow and public apply target plus bulk maxRows even when targeting one row. Harvest adds two report dimensions and sum, reusing its read budget (this is a limited candidate route, not expanded formal support). The explicit knobs are the same intent across forms, not five different runtime features. H uses explicit keys/deadline strings and arrays; E adds only host import/literal wrappers. H does not replace DSL expressions with arbitrary host code.

## Disposition

Recommend independent DSL for blank-page authoring, E for existing host source holding DSL, H for structured data authoring when object keys are more convenient. This recommendation is about discovery and edit ergonomics, not shortest source being best. Existing five forms are documented supported input; package manifest still specifically accepts .aip, not an assumption of identical deployment entry points. The actual duplicated expression is E wrapping the same DSL vs H data encoding of the same semantics; no distinct temporary grammar or semantic feature is justified for removal by this sample. Removing or deprecating any existing supported format or changing required budgets/bulk defaults is a public compatibility decision and requires broader evidence and owner scope. No grammar or defaults were changed. Added guide clarifies wrapper imports and comparison command. Independent review and representative broader coverage remain outstanding.
