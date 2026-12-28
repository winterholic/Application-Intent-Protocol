import { define } from "@aip/define";
export const app = define({
  "actor": "Gardener",
  "resources": {
    "Gardener": {
      "fields": {
        "id": "Id"
      }
    },
    "Harvest": {
      "fields": {
        "id": "Id",
        "variety": "Text(1..40)",
        "weight": "Decimal(8,2)",
        "picked": "Date"
      },
      "rows": "true",
      "read": {
        "select": [
          "id",
          "variety",
          "weight",
          "picked"
        ],
        "filter": [
          "variety.eq"
        ],
        "sort": [
          "id"
        ],
        "budget": {
          "rows": 20,
          "depth": 1,
          "deadline": "1s",
          "cost": 80
        },
        "report": [
          "variety.value",
          "picked.month"
        ],
        "reportSum": "weight"
      }
    }
  }
});
