use spike_v1_fixture::{load_str, Form};
const DEF: &str = "
resource Member { fields { id: Id; suspended: Bool } }
actor Member
resource Note {
  fields { id: Id; body: Text }
  rows read when not actor.suspended
  expose read { select id, body; sort id; budget { rows 10; depth 1; deadline 2s; cost 1000 } }
}
";
// A named predicate must not alter the null semantics of a direct runtime policy.
#[test]
fn negated_named_boolean_rule_preserves_direct_policy_sql() {
    use spike_v2_read::sqlgen::{Ctx, Dialect, Env};
    for dialect in [Dialect::Postgres, Dialect::MySql] {
        for actor in [None, Some(1)] {
            let mut generated = Vec::new();
            for policy in ["not actor.suspended", "not suspended(actor)", "not suspendedAgain(actor)"] {
                let source = DEF
                    .replace(
                        "actor Member",
                        "actor Member\npredicate suspended(m: Member) = m.suspended\npredicate suspendedAgain(m: Member) = suspended(m)",
                    )
                    .replace("not actor.suspended", policy);
                let facts = load_str(&source, Form::A).unwrap_or_else(|e| panic!("{policy}: {e:?}")).execution;
                let mut cx = Ctx::new(&facts, actor, "2026-10-13T00:00:00Z").with_dialect(dialect);
                let sql = cx.cond(&facts["resources"]["Note"]["rowRead"], &Env::default()).unwrap();
                assert!(sql.ends_with(" IS FALSE)"), "{policy}: {sql}");
                generated.push((sql, cx.params.values));
            }
            assert_eq!(generated[0], generated[1]);
            assert_eq!(generated[0], generated[2]);
        }
    }
}

#[test]
fn named_boolean_rule_positive_compound_and_inline_semantics_stay_unchanged() {
    use spike_v2_read::sqlgen::{Ctx, Dialect, Env};
    let definitions = "actor Member\npredicate suspended(m: Member) = m.suspended\npredicate combined(m: Member) = m.suspended and m.id = m.id";
    for dialect in [Dialect::Postgres, Dialect::MySql] {
        for actor in [None, Some(1)] {
            for (direct, named, inline) in [
                ("actor.suspended", "suspended(actor)", false),
                ("not (actor.suspended and actor.id = actor.id)", "not combined(actor)", false),
                ("not actor.suspended", "not suspended(actor)", true),
            ] {
                let compile = |rule: &str| {
                    let source = DEF.replace("actor Member", definitions).replace("not actor.suspended", rule);
                    let facts = load_str(&source, Form::A).unwrap_or_else(|e| panic!("{rule}: {e:?}")).execution;
                    let mut cx = Ctx::new(&facts, actor, "2026-10-13T00:00:00Z").with_dialect(dialect);
                    cx.inline = inline;
                    let sql = cx.cond(&facts["resources"]["Note"]["rowRead"], &Env::default()).unwrap();
                    (sql, cx.params.values)
                };
                assert_eq!(compile(direct), compile(named), "{direct} / {named}");
            }
        }
    }
}
