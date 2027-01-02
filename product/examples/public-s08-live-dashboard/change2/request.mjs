export function ingest(code, station, occurred, grams) {
  return {atomic:[{create:"WeightEntry",values:{code,station,occurred,grams}}]};
}
export const dashboard=()=>({});
export function utcRange(from, until) {
  return {filter:[{field:"occurred",op:"gte",value:from},
    {field:"occurred",op:"lt",value:until}]};
}
export function correct(id, correctionCode, delta) {
  return {apply:"WeightEntry.correct",target:{ids:[id]},
    input:{correctionCode,delta}};
}
