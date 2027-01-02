export function ingest(code, station, occurred, grams) {
  return {atomic:[{create:"WeightEntry",values:{code,station,occurred,grams}}]};
}
export const dashboard=()=>({});
export function utcRange(from, until) {
  return {filter:[{field:"occurred",op:"gte",value:from},
    {field:"occurred",op:"lt",value:until}]};
}
export function addWeight(id, correctionNo, magnitude) {
  return {apply:"WeightEntry.addWeight",target:{ids:[id]},
    input:{correctionNo,magnitude}};
}
export function removeWeight(id, correctionNo, magnitude) {
  return {apply:"WeightEntry.removeWeight",target:{ids:[id]},
    input:{correctionNo,magnitude}};
}
