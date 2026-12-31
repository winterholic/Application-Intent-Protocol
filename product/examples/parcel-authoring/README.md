# Parcel packing — one intent in five authoring forms

The same declaration exposes a read, an ordinary fixed transition, a partial nullable note update and a bounded compose. Start with either independent DSL or the structured H form; choosing a form does not change the execution meaning. This toy offline example has no infrastructure dependencies and is not an operational service.

Create a new directory and save the two complete blocks below as `parcel.aip` and `parcel.h.ts` in that directory. Use the exact same content to compare them; the first is generally the shortest way to author a new definition.

## parcel.aip

```aip
actor Technician
resource Technician { fields { id: Id } }
resource Parcel {
  fields { id: Id; label: Text(1..50); packed: Bool; note: Text(1..120)? }
  rows read when true
  expose read {
    select id, label, packed, note
    filter packed.eq
    sort id
    budget { rows 30; depth 1; deadline 1s; cost 100 }
  }
  transition pack { from packed = false; to packed = true; allow actor != null }
  transition annotate { from true; patch note; allow actor != null }
  expose apply pack { target id; bulk maxRows 2 }
  expose apply annotate { target id; bulk maxRows 1 }
  expose compose { bulk maxRows 2; transitions pack }
}
```

## parcel.h.ts

```ts
import { define } from "@aip/define";
export const app = define({
  "actor": "Technician",
  "resources": {
    "Technician": { "fields": { "id": "Id" } },
    "Parcel": {
      "fields": { "id": "Id", "label": "Text(1..50)", "packed": "Bool", "note": "Text(1..120)?" },
      "rows": "true",
      "read": {
        "select": ["id", "label", "packed", "note"],
        "filter": ["packed.eq"], "sort": ["id"],
        "budget": { "rows": 30, "depth": 1, "deadline": "1s", "cost": 100 }
      },
      "transitions": {
        "pack": { "from": "packed = false", "to": "packed = true", "allow": "actor != null" },
        "annotate": { "from": "true", "patch": ["note"], "allow": "actor != null" }
      },
      "exposeApply": {
        "pack": { "target": ["id"], "bulkMaxRows": 2 },
        "annotate": { "target": ["id"], "bulkMaxRows": 1 }
      },
      "exposeCompose": { "bulkMaxRows": 2, "transitions": ["pack"] }
    }
  }
});
```

For `parcel.e.ts` and `parcel.e.py`, wrap the exact independent DSL with the following shell commands; for `parcel.h.py`, replace only the host wrapper. No host code is executed by the CLI and the H body uses only strings, numbers, lists and objects.

```sh
{ printf 'import { aip } from "@aip/define";\nexport const app = aip`\n'; cat parcel.aip; printf '`;\n'; } > parcel.e.ts
{ printf 'from aip.define import aip\ndefinition = aip("""\n'; cat parcel.aip; printf '""")\n'; } > parcel.e.py
{ printf 'from aip.define import define\ndefinition = define({\n'; sed '1,2d;$d' parcel.h.ts; printf '})\n'; } > parcel.h.py
for definition in parcel.aip parcel.e.ts parcel.e.py parcel.h.ts parcel.h.py; do
  aip service check "$definition" --for-postgres-init
  aip service diff "$definition" --against parcel.aip --wire decimal --canonical
done
```

The local checks should succeed and each diff show `executionChanged: false`, `contractChanged: false`, and identical canonical and legacy fingerprints in that wire mode. Repeat with `--wire safe` to use numeric IDs. Format equality is not a deployment or schema migration check.

Generate both SDK bindings from any form without running a host compiler:

```sh
out=$(mktemp -d)
aip service gen parcel.h.ts --wire decimal --lang ts --out "$out/parcel.ts"
aip service gen parcel.h.py --wire decimal --lang python --out "$out/parcel.py"
```

## The existing write contracts

In decimal wire mode, save each JSON object separately as `request.json`. Validate with `aip service explain-write parcel.aip --wire decimal --request request.json`. The nullable `note` may be explicitly cleared, and the fixed transition can be composed for at most two targets. A partial patch uses `values` at the top level of its apply request. A write explanation checks structure only; no database rows, authorization, effects or commit are observed.

```json
{"apply":"Parcel.annotate","target":{"ids":["1"]},"values":{"note":null}}
```

```json
{"compose":"Parcel","targets":{"ids":["1","2"]},"steps":[{"transition":"pack"}]}
```

The fixed `pack` is the single allowed compose transition; the `annotate` patch takes caller values and is not admitted as a compose step. For a manual note and fixed packing step in one atomic request, use the bundle below. This changes the declaration less than inventing another transition or compose value source.

```json
{"atomic":[{"apply":"Parcel.annotate","target":{"ids":["1"]},"values":{"note":"Fragile"}},{"compose":"Parcel","targets":{"ids":["1","2"]},"steps":[{"transition":"pack"}]}]}
```

See [general update](../../GENERAL-UPDATE.md) and [SDK composition](../../SDK.md#묶음bundle과-조합compose).
