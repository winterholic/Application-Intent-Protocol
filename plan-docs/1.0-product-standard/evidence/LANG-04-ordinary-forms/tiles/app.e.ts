import { aip } from "@aip/define";
export const app = aip`
resource Observer { fields { id: Id } }
actor Observer
resource Tile {
  fields { id: Id; color: Text(1..30); size: Int(1..20) }
  rows read when true
  expose read {
    select id, color, size
    filter color.eq
    sort id
    budget { rows 20; depth 1; deadline 1s; cost 80 }
  }
}
`;
