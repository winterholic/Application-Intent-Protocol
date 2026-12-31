// Neutral standalone count/distinct/signed sum response boundary.
export const source = `resource Reader { fields { id: Id; active: Bool } }
actor Reader
access viewTotals(r: Reader) = r.active = true
resource Entry {
 fields { id: Id; category: Text(1..20); adjustment: Int(-20..20) }
 rows read when true
}
resource Summary {
 fields { id: Id }
 aggregate entryCount: Int { input { category: Text(1..20) }; source Entry; sourceAccess viewTotals(actor); where category = input.category; callerFilter none; rowOutput none; release count }
 expose aggregate entryCount
 aggregate distinctCount: Int { input { category: Text(1..20) }; source Entry; sourceAccess viewTotals(actor); where category = input.category; callerFilter none; rowOutput none; release countDistinct(adjustment) }
 expose aggregate distinctCount
 aggregate signedTotal: Int { input { category: Text(1..20) }; source Entry; sourceAccess viewTotals(actor); where category = input.category; callerFilter none; rowOutput none; release sum(adjustment) }
 expose aggregate signedTotal
}
`;
