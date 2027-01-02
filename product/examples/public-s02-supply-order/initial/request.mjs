// App-specific native request construction; all values and branch guards are validated by AIP.
export function placement({owner,code,firstCode,secondCode,stockA,stockB,qtyA,qtyB}) {
 const values={owner,code,firstCode,secondCode,stockA,stockB,qtyA,qtyB,unitA:1,unitB:1,totalA:qtyA,totalB:qtyB,state:"draft"};
 const transitions=["prepareQuote","quote"];
 transitions.push("reserve");
 return {atomic:[{create:"SupplyOrder",values},{compose:"SupplyOrder",targets:{created:0},steps:transitions.map(transition=>({transition}))}]};
}
