import { aip } from "@aip/define";
export const app = aip`
resource Operator { fields { id: Id } }
actor Operator
resource KilnBatch {
  fields { id: Id; label: Text(1..40); cooled: Bool }
  rows read when true
  expose read {
    select id, label, cooled
    filter cooled.eq
    sort id
    budget { rows 20; depth 1; deadline 1s; cost 80 }
  }
  transition cool {
    from cooled = false
    to cooled = true
    allow actor != null
  }
  expose apply cool { target id; bulk maxRows 1 }
}
`;
