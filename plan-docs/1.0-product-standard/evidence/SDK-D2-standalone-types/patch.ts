type Patch = { heading: string; note?: string | null } | { heading?: string; note: string | null };
declare function update(values: Patch): void;
update({heading:"new"});
update({note:null});
update({heading:"new",note:"n"});
update({heading:"new",note:null});
const single = {heading:"new"}; update(single);
const nullable = {note:null}; update(nullable);
// @ts-expect-error missing argument
update();
// @ts-expect-error empty values
update({});
// @ts-expect-error explicit undefined
update({heading:undefined});
// @ts-expect-error nonnullable heading
update({heading:null});
// @ts-expect-error unknown literal field
update({heading:"new",extra:1});
// @ts-expect-error optional-only variable not proof of one key
const opt: {heading?: string; note?: string|null} = {}; update(opt);
const mixed = {heading:"new",extra:1}; update(mixed); // structural variable extra property accepted
