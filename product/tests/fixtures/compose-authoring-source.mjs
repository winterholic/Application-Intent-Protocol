// Ordinary compose values: exact declared source types, nullable source and
// target, non-reference constants and a parameterless transition.
export const source = `
resource Editor { fields { id: Id } }
actor Editor
resource Folder { fields { id: Id } rows read when true }
resource Draft {
 fields { id: Id; owner: Editor; title: Text; occurred: Time; link: Url; memo: Text?; state: Text; unrelated: Text }
 rows read when true
 transition mark { from true; allow true; to state = "marked" }
 expose apply mark { target id; bulk maxRows 2 }
 expose read { select id,title,occurred,link,memo,state; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
 expose compose { bulk maxRows 2; transitions mark; create Note from id, owner, title, occurred, link, memo }
}
resource Note {
 fields { id: Id; owner: Editor; draft: Draft?; title: Text; occurred: Time; link: Url; memo: Text? }
 rows read when true
 expose create { allow actor != null; fields owner,draft,title,occurred,link,memo }
 expose read { select id,title,occurred,link,memo; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
}
`;
