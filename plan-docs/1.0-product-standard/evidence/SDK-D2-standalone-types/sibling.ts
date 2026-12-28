type Patch = { heading: string; note?: string | null } | { heading?: string; note: string | null };
declare function update(values: Patch): void;
update({heading:"new",note:undefined});
