import { define } from "@aip/define";
export const app = define({
  "actor": "Technician",
  "resources": {
    "Technician": {
      "fields": {
        "id": "Id"
      }
    },
    "Parcel": {
      "fields": {
        "id": "Id",
        "label": "Text(1..50)",
        "packed": "Bool",
        "note": "Text(1..120)?"
      },
      "rows": "true",
      "read": {
        "select": [
          "id",
          "label",
          "packed",
          "note"
        ],
        "filter": [
          "packed.eq"
        ],
        "sort": [
          "id"
        ],
        "budget": {
          "rows": 30,
          "depth": 1,
          "deadline": "1s",
          "cost": 100
        }
      },
      "transitions": {
        "pack": {
          "from": "packed = false",
          "to": "packed = true",
          "allow": "actor != null"
        },
        "annotate": {
          "from": "true",
          "patch": [
            "note"
          ],
          "allow": "actor != null"
        }
      },
      "exposeApply": {
        "pack": {
          "target": [
            "id"
          ],
          "bulkMaxRows": 2
        },
        "annotate": {
          "target": [
            "id"
          ],
          "bulkMaxRows": 1
        }
      },
      "exposeCompose": {
        "bulkMaxRows": 2,
        "transitions": [
          "pack",
          "annotate"
        ]
      }
    }
  }
});
