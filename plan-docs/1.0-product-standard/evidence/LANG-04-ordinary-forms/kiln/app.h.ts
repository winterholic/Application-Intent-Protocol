import { define } from "@aip/define";
export const app = define({
  "actor": "Operator",
  "resources": {
    "Operator": {
      "fields": {
        "id": "Id"
      }
    },
    "KilnBatch": {
      "fields": {
        "id": "Id",
        "label": "Text(1..40)",
        "cooled": "Bool"
      },
      "rows": "true",
      "read": {
        "select": [
          "id",
          "label",
          "cooled"
        ],
        "filter": [
          "cooled.eq"
        ],
        "sort": [
          "id"
        ],
        "budget": {
          "rows": 20,
          "depth": 1,
          "deadline": "1s",
          "cost": 80
        }
      },
      "transitions": {
        "cool": {
          "from": "cooled = false",
          "to": "cooled = true",
          "allow": "actor != null"
        }
      },
      "exposeApply": {
        "cool": {
          "target": [
            "id"
          ],
          "bulkMaxRows": 1
        }
      }
    }
  }
});
