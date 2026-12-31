// Neutral ordinary aggregate declaration owned by the catalog, generated sidecar and native SDK tests.
export const source = `resource Researcher { fields { id: Id; active: Bool } }
actor Researcher
enum GaugeState { READY, SERVICED }
access activeResearcher(r: Researcher) = r.active = true
resource Site {
  fields { id: Uuid; label: Text }
  rows read when true
  expose read { select id,label; filter label.eq; sort id; budget { rows 20; depth 1; deadline 1s; cost 100 } }
}
resource Gauge {
  fields { id: Id; site: Site; label: Text(1..30); reading: Int(0..50); note: Text?; state: GaugeState; amount: Decimal(8,2) }
  rows read when true
  expose read { select id,label,site,reading,note,state,amount; refIds site; filter id.in,site.eq,label.prefix,label.fullText,note.isNull,reading.gte,state.in,amount.lte; sort id; budget { rows 20; depth 1; deadline 1s; cost 100 } }
}
resource RawReading {
  fields { id: Id; reading: Int }
  rows read when true
}
resource Report {
  fields { id: Id }
  aggregate countByInput: Int {
    input { siteId: Site.Id; gaugeId: Gauge.Id; minimum: Int(1..50); note: Text? }
    source Gauge
    sourceAccess activeResearcher(actor)
    where site.id = input.siteId and reading >= input.minimum
    callerFilter read
    rowOutput none
    release count
  }
  expose aggregate countByInput
  aggregate totalAmount: Decimal(22,2) {
    input { siteId: Site.Id }
    source Gauge
    sourceAccess activeResearcher(actor)
    where true and site.id = input.siteId
    callerFilter read
    rowOutput none
    release sum(amount)
  }
  expose aggregate totalAmount
  aggregate fixedCount: Int {
    source Gauge
    sourceAccess activeResearcher(actor)
    callerFilter none
    rowOutput none
    release count
  }
  expose aggregate fixedCount
  aggregate rawCount: Int {
    source RawReading
    sourceAccess activeResearcher(actor)
    callerFilter read
    rowOutput none
    release count
  }
  expose aggregate rawCount
  aggregate internalCount: Int {
    source Gauge
    sourceAccess activeResearcher(actor)
    callerFilter none
    rowOutput none
    release count
  }
}
`;
