export function create(resource, values) {
  return {atomic:[{create:resource,values}]};
}
export function roster(workshop) {
  return {read:"RosterSeat",
    select:["id","workshop","role",{person:{select:["id","label"]}}],
    filter:[{field:"workshop",op:"eq",value:workshop}],
    sort:[{field:"id",dir:"asc"}]};
}
export function departmentTeams(department) {
  return {read:"WorkTeam",select:["id","workshop","department","code"],
    filter:[{field:"department",op:"eq",value:department}],
    sort:[{field:"code",dir:"asc"},{field:"id",dir:"asc"}]};
}
export function teamMembers(team) {
  return {read:"WorkTeamSeat",select:["id","team","seat"],
    filter:[{field:"team",op:"eq",value:team}],
    sort:[{field:"id",dir:"asc"}]};
}
export function promote(id) {
  return {apply:"RosterSeat.promote",target:{ids:[id]}};
}
export function move(id, department) {
  return {apply:"WorkTeam.move",target:{ids:[id]},values:{department}};
}
