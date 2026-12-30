import { aip } from "@aip/define";
export const app = aip`
resource Technician { fields { id: Id } }
actor Technician
resource Parcel {
  fields { id: Id; label: Text(1..50); packed: Bool; note: Text(1..120)? }
  rows read when true
  expose read {
    select id, label, packed, note
    filter packed.eq
    sort id
    budget { rows 30; depth 1; deadline 1s; cost 100 }
  }
  transition pack {
    from packed = false
    to packed = true
    allow actor != null
  }
  transition annotate {
    from true
    patch note
    allow actor != null
  }
  expose apply pack { target id; bulk maxRows 2 }
  expose apply annotate { target id; bulk maxRows 1 }
  expose compose {
    bulk maxRows 2
    transitions pack, annotate
  }
}
`;
