export function ingest(code, station, occurred, grams) {
  return {atomic:[{create:"WeightEntry",values:{code,station,occurred,grams}}]};
}
export const dashboard=()=>({});
