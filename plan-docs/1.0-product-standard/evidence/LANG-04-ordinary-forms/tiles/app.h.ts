import { define } from "@aip/define";
export const app = define({
  "actor": "Observer",
  "resources": {
    "Observer": {
      "fields": {
        "id": "Id"
      }
    },
    "Tile": {
      "fields": {
        "id": "Id",
        "color": "Text(1..30)",
        "size": "Int(1..20)"
      },
      "rows": "true",
      "read": {
        "select": [
          "id",
          "color",
          "size"
        ],
        "filter": [
          "color.eq"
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
      }
    }
  }
});
