// Neutral ordinary direct create definition. Database defaults are declarations
// here; actual adoption/default materialization is covered by native fixtures.
export const source=`
resource Editor { fields { id: Id } }
actor Editor
resource Folder { fields { id: Uuid } rows read when true }
resource Draft {
 fields { id: Id; title: Text(1..30); owner: Editor; folder: Folder?; occurred: Time; link: Url; fallback: Url?; priority: Int(0..5) default database; memo: Text? default database }
 rows read when true
 expose create { allow actor != null; fields title, owner, folder, occurred, link, fallback, priority, memo }
}
resource Ticket {
 fields { id: Id; title: Text; priority: Int(0..5) default database; memo: Text? default database }
 rows read when true
 expose create { allow actor != null; fields title, priority, memo }
}
resource Plain {
 fields { id: Id; label: Text }
 rows read when true
 expose create { allow actor != null; fields label }
}
resource Hidden { fields { id: Id; occurred: Time } }
`;
