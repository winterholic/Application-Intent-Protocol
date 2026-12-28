import { aip } from "@aip/define";
export const app = aip`
resource Gardener { fields { id: Id } }
actor Gardener
resource Harvest {
  fields { id: Id; variety: Text(1..40); weight: Decimal(8,2); picked: Date }
  rows read when true
  expose read {
    select id, variety, weight, picked
    filter variety.eq
    sort id
    budget { rows 20; depth 1; deadline 1s; cost 80 }
    report variety.value, picked.month
    reportSum weight
  }
}
`;
