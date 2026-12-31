// Neutral identity-bearing natural-key writes with the same existing conflict rule.
export const source = `resource Keeper { fields { id: Id } rows read when true }
actor Keeper
${[["InventoryBin","Id"],["ArchiveBin","Uuid"]].map(([name,id])=>`resource ${name} {
 fields { id: ${id}; keeper: Keeper; code: Text(1..20); quantity: Int(0..20) }
 rows read when keeper = actor
 unique keeper, code
 expose create { allow keeper = actor; fields keeper,code,quantity }
 expose read { select id,code,quantity; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
 transition replenish { input { delta: Int(1..3) }; from true; allow keeper = actor; to quantity = quantity + input.delta }
 expose apply replenish { target id; bulk maxRows 1 }
 expose upsert { key keeper,code; onConflict replenish }
}`).join("\n")}`;
