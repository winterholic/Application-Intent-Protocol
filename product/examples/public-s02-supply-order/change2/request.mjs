// App-specific native request construction; all values and branch guards are validated by AIP.
export function placement({owner,code,firstCode,secondCode,stockA,stockB,qtyA,qtyB}) {
 const values={owner,code,firstCode,secondCode,stockA,stockB,qtyA,qtyB,unitA:1,unitB:1,totalA:qtyA,totalB:qtyB,state:"draft",discountA:0,discountB:0,deductA:10,deductB:10,activeA:true,activeB:true};
 const transitions=["prepareQuote","quote"];
 const tier=qtyA>=5?(qtyB>=5?"Both":"First"):(qtyB>=5?"Second":"None");
 transitions.push("tier"+tier,"roundTier","scaleTier","price"+tier);
 transitions.push("reserve");
 return {atomic:[{create:"SupplyOrder",values},{compose:"SupplyOrder",targets:{created:0},steps:transitions.map(transition=>({transition}))}]};
}
