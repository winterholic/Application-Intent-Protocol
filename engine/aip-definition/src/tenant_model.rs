//! Prospective SEC-02, test-only structural validator. Not a product tenant declaration.
//! No runtime, parser, generated facts, digest, policy or execution integration.
//! Run against an ordinary semantically valid Spec; this unit additionally rejects
//! unsupported structural shapes. It cannot establish database or membership-row facts.

use crate::ast::{Effect, Field, Resource, Spec};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq)]
enum Class {
    Root,
    Actor,
    Membership,
    Scoped { owner: String },
    Global,
}

#[derive(Debug, Clone)]
struct Model {
    root: String,
    actor: String,
    membership: String,
    membership_actor: String,
    membership_root: String,
    membership_active: String,
    classes: Vec<(String, Class)>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Edge {
    from: String,
    field: String,
    to: String,
}

#[derive(Debug, PartialEq, Eq)]
struct Validated {
    classes: BTreeMap<String, Class>,
    // Every additional scoped-to-scoped reference needs runtime same-root validation.
    // The owner edge and root references are validated at runtime as well.
    same_root_edges: Vec<Edge>,
}

#[derive(Debug, PartialEq, Eq)]
enum Refusal {
    DuplicateResource(String),
    DuplicateField(String, String),
    DuplicateClass(String),
    UnknownClass(String),
    Unclassified(String),
    Role(String),
    InvalidField(String, String),
    MissingMembershipUnique,
    MetadataMutation(String),
    OwnerMutation(String),
    UnsupportedWorker(String),
    ForbiddenReference(Edge),
}

fn field<'a>(resource: &'a Resource, name: &str) -> Result<&'a Field, Refusal> {
    resource.fields.iter().find(|f| f.name == name).ok_or_else(|| Refusal::InvalidField(resource.name.clone(), name.into()))
}

fn exact_field(resource: &Resource, name: &str, ty: &str) -> Result<(), Refusal> {
    let f = field(resource, name)?;
    let t = &f.ty;
    if t.name != ty || t.id_of || t.nullable || t.encrypted.is_some() || t.database_default || t.range.is_some() || t.decimal.is_some() {
        return Err(Refusal::InvalidField(resource.name.clone(), name.into()));
    }
    Ok(())
}

fn validate(spec: &Spec, model: &Model) -> Result<Validated, Refusal> {
    let mut resources = BTreeMap::new();
    for r in &spec.resources {
        if resources.insert(r.name.clone(), r).is_some() {
            return Err(Refusal::DuplicateResource(r.name.clone()));
        }
        let mut seen = BTreeSet::new();
        for f in &r.fields {
            if !seen.insert(&f.name) {
                return Err(Refusal::DuplicateField(r.name.clone(), f.name.clone()));
            }
        }
    }
    let mut classes = BTreeMap::new();
    for (name, class) in &model.classes {
        if !resources.contains_key(name) {
            return Err(Refusal::UnknownClass(name.clone()));
        }
        if classes.insert(name.clone(), class.clone()).is_some() {
            return Err(Refusal::DuplicateClass(name.clone()));
        }
    }
    for name in resources.keys() {
        if !classes.contains_key(name) {
            return Err(Refusal::Unclassified(name.clone()));
        }
    }
    if model.root == model.actor || model.root == model.membership || model.actor == model.membership {
        return Err(Refusal::Role("distinct root/actor/membership required".into()));
    }
    if !spec.actor.as_ref().is_some_and(|(a, _)| a == &model.actor) {
        return Err(Refusal::Role(model.actor.clone()));
    }
    for (name, wanted) in [(&model.root, Class::Root), (&model.actor, Class::Actor), (&model.membership, Class::Membership)] {
        if classes.get(name) != Some(&wanted) {
            return Err(Refusal::Role(name.clone()));
        }
    }
    for (name, class) in &classes {
        if (matches!(class, Class::Root) && name != &model.root)
            || (matches!(class, Class::Actor) && name != &model.actor)
            || (matches!(class, Class::Membership) && name != &model.membership)
        {
            return Err(Refusal::Role(name.clone()));
        }
    }
    // First slice deliberately accepts only ordinary, non-shared numeric Id metadata.
    for name in [&model.root, &model.actor, &model.membership] {
        exact_field(resources[name], "id", "Id")?;
    }

    let membership = resources[&model.membership];
    if [&model.membership_actor, &model.membership_root, &model.membership_active].iter().any(|name| name.as_str() == "id")
        || BTreeSet::from([&model.membership_actor, &model.membership_root, &model.membership_active]).len() != 3
    {
        return Err(Refusal::Role(model.membership.clone()));
    }
    exact_field(membership, &model.membership_actor, &model.actor)?;
    exact_field(membership, &model.membership_root, &model.root)?;
    exact_field(membership, &model.membership_active, "Bool")?;
    let pair = BTreeSet::from([&model.membership_actor, &model.membership_root]);
    if !membership.uniques.iter().any(|(fields, _)| fields.len() == 2 && fields.iter().map(|(f, _)| f).collect::<BTreeSet<_>>() == pair) {
        return Err(Refusal::MissingMembershipUnique);
    }

    let mut edges = Vec::new();
    for (name, r) in &resources {
        if let Class::Scoped { owner } = &classes[name] {
            if owner == "id" {
                return Err(Refusal::InvalidField(name.clone(), owner.clone()));
            }
            exact_field(r, owner, &model.root)?;
        }
        for f in &r.fields {
            let Some(target) = classes.get(&f.ty.name) else {
                if f.ty.id_of {
                    return Err(Refusal::InvalidField(name.clone(), f.name.clone()));
                }
                continue;
            };
            let edge = Edge { from: name.clone(), field: f.name.clone(), to: f.ty.name.clone() };
            // Do not mistake typed scalar Id<T> or shared primary identity for an owned Ref.
            if f.ty.id_of || f.name == "id" {
                return Err(Refusal::ForbiddenReference(edge));
            }
            let authorized_shape = match (&classes[name], target) {
                (Class::Membership, Class::Actor) => f.name == model.membership_actor,
                (Class::Membership, Class::Root) => f.name == model.membership_root,
                (Class::Scoped { .. }, Class::Root | Class::Scoped { .. }) => {
                    edges.push(edge.clone());
                    true
                }
                // Scoped may point to declared global data, but not metadata; normal existing reference
                // visibility continues to apply at runtime. No inferred relationship grants.
                (Class::Scoped { .. } | Class::Global, Class::Global) => true,
                _ => false,
            };
            if !authorized_shape {
                return Err(Refusal::ForbiddenReference(edge));
            }
        }
    }

    // Closed-world first slice: cannot prove trusted administration, so refuse every
    // metadata mutation path represented by the AST, including internally exposed effects.
    // The first staged shape does not support scoped creates either (no server stamping yet).
    let protected = |name: &str| matches!(classes.get(name), Some(Class::Root | Class::Actor | Class::Membership));
    let owner_of = |name: &str| match classes.get(name) {
        Some(Class::Scoped { owner }) => Some(owner.as_str()),
        _ => None,
    };
    for (name, r) in &resources {
        if protected(name) && (r.expose_create.is_some() || !r.transitions.is_empty() || !r.expose_apply.is_empty() || r.expose_compose.is_some()) {
            return Err(Refusal::MetadataMutation(name.clone()));
        }
        if let Some(owner) = owner_of(name) {
            if r.expose_create.is_some()
                || r.transitions.iter().any(|t| t.patch.iter().any(|(field, _)| field == owner) || t.to.iter().any(|(field, _)| field == owner))
            {
                return Err(Refusal::OwnerMutation(name.clone()));
            }
        }
        if let Some(compose) = &r.expose_compose {
            for (target, _, _) in &compose.creates {
                if protected(target) {
                    return Err(Refusal::MetadataMutation(target.clone()));
                }
                if owner_of(target).is_some() {
                    return Err(Refusal::OwnerMutation(target.clone()));
                }
            }
        }
        for t in &r.transitions {
            for effect in &t.effects {
                let (target, creates, updates) = match effect {
                    Effect::Create { resource, .. } => (resource, true, None),
                    Effect::Update { resource, values, .. } => (resource, false, Some(values)),
                    Effect::Delete { resource, .. } => (resource, false, None),
                    Effect::Notify { .. } => continue,
                };
                if protected(target) {
                    return Err(Refusal::MetadataMutation(target.clone()));
                }
                if let Some(owner) = owner_of(target) {
                    if creates || updates.is_some_and(|v| v.iter().any(|(field, _)| field == owner)) {
                        return Err(Refusal::OwnerMutation(target.clone()));
                    }
                }
            }
        }
    }
    // Worker access and arbitrary external effects are not provable from only this AST slice.
    // Rather than infer safety from declared access, refuse all extensions/operations here.
    for (name, r) in &resources {
        if !r.extensions.is_empty() {
            return Err(Refusal::UnsupportedWorker(name.clone()));
        }
    }
    if !spec.operations.is_empty() {
        return Err(Refusal::UnsupportedWorker("operations".into()));
    }

    edges.sort();
    Ok(Validated { classes, same_root_edges: edges })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::parse_spec;

    const BASE: &str = r#"
actor Member
resource Org { fields { id: Id; name: Text } rows read when true }
resource Member { fields { id: Id; name: Text } rows read when id = actor.id }
resource Membership {
 fields { id: Id; member: Member; org: Org; active: Bool }
 unique member, org
 rows read when member = actor
}
resource Catalog { fields { id: Id; name: Text } rows read when true }
resource Note { fields { id: Id; org: Org; body: Text; catalog: Catalog } rows read when true }
resource Comment { fields { id: Id; org: Org; note: Note; body: Text } rows read when true }
"#;

    fn model() -> Model {
        Model {
            root: "Org".into(),
            actor: "Member".into(),
            membership: "Membership".into(),
            membership_actor: "member".into(),
            membership_root: "org".into(),
            membership_active: "active".into(),
            classes: vec![
                ("Org".into(), Class::Root),
                ("Member".into(), Class::Actor),
                ("Membership".into(), Class::Membership),
                ("Catalog".into(), Class::Global),
                ("Note".into(), Class::Scoped { owner: "org".into() }),
                ("Comment".into(), Class::Scoped { owner: "org".into() }),
            ],
        }
    }

    fn spec(source: &str) -> Spec {
        parse_spec(source, 1, 1).unwrap_or_else(|d| panic!("parse: {d:?}"))
    }

    fn verdict(source: &str) -> Result<Validated, Refusal> {
        validate(&spec(source), &model())
    }

    #[test]
    fn positive_actual_semantic_spec_and_edges_are_deterministic() {
        let s = spec(BASE);
        crate::sema::analyze(&s).expect("ordinary semantic validity");
        let a = validate(&s, &model()).unwrap();
        let mut m = model();
        m.classes.reverse();
        let mut reordered = s.clone();
        reordered.resources.reverse();
        let b = validate(&reordered, &m).unwrap();
        assert_eq!(a, b);
        assert_eq!(
            a.same_root_edges.iter().map(|e| (e.from.as_str(), e.field.as_str(), e.to.as_str())).collect::<Vec<_>>(),
            [("Comment", "note", "Note"), ("Comment", "org", "Org"), ("Note", "org", "Org")]
        );
        assert!(!a.same_root_edges.iter().any(|e| e.to == "Catalog"));
    }

    #[test]
    fn actor_and_role_binding_and_coverage_refused() {
        for name in ["Member", "Org", "Membership", "Catalog", "Comment", "Note"] {
            let mut m = model();
            m.classes.retain(|(n, _)| n != name);
            assert_eq!(validate(&spec(BASE), &m), Err(Refusal::Unclassified(name.into())));
        }
        let mut m = model();
        m.classes.push(("Org".into(), Class::Root));
        assert_eq!(validate(&spec(BASE), &m), Err(Refusal::DuplicateClass("Org".into())));
        let mut m = model();
        m.classes.push(("Ghost".into(), Class::Global));
        assert_eq!(validate(&spec(BASE), &m), Err(Refusal::UnknownClass("Ghost".into())));
        let mut m = model();
        m.classes.iter_mut().find(|(n, _)| n == "Catalog").unwrap().1 = Class::Root;
        assert_eq!(validate(&spec(BASE), &m), Err(Refusal::Role("Catalog".into())));
        let mut m = model();
        m.actor = "Org".into();
        assert!(matches!(validate(&spec(BASE), &m), Err(Refusal::Role(_))));
        assert!(matches!(verdict(&BASE.replace("actor Member", "actor principal")), Err(Refusal::Role(_))));
    }

    #[test]
    fn membership_fields_and_uniqueness_are_structural_gate() {
        for (replacement, expected) in [
            ("member: Org; org: Org; active: Bool", "member"),
            ("member: Member; org: Member; active: Bool", "org"),
            ("member: Member; org: Org; active: Text", "active"),
            ("member: Member; org: Org", "active"),
            ("org: Org; active: Bool", "member"),
        ] {
            assert_eq!(
                verdict(&BASE.replace("member: Member; org: Org; active: Bool", replacement)),
                Err(Refusal::InvalidField("Membership".into(), expected.into()))
            );
        }
        let mut s = spec(BASE);
        for name in ["member", "org", "active"] {
            let mut candidate = s.clone();
            candidate
                .resources
                .iter_mut()
                .find(|r| r.name == "Membership")
                .unwrap()
                .fields
                .iter_mut()
                .find(|f| f.name == name)
                .unwrap()
                .ty
                .nullable = true;
            assert_eq!(validate(&candidate, &model()), Err(Refusal::InvalidField("Membership".into(), name.into())));
        }
        assert!(verdict(&BASE.replace("unique member, org", "unique org, member")).is_ok());
        for bad in ["", "unique member", "unique member, active", "unique member, org, active", "unique member, member"] {
            assert_eq!(verdict(&BASE.replace("unique member, org", bad)), Err(Refusal::MissingMembershipUnique));
        }
        // A synthetic AST typed scalar Id<T> cannot masquerade as direct Ref.
        s.resources.iter_mut().find(|r| r.name == "Membership").unwrap().fields.iter_mut().find(|f| f.name == "member").unwrap().ty.id_of = true;
        assert_eq!(validate(&s, &model()), Err(Refusal::InvalidField("Membership".into(), "member".into())));
    }

    #[test]
    fn root_and_ownership_ref_shape_fail_closed() {
        assert_eq!(
            verdict(&BASE.replace("resource Org { fields { id: Id", "resource Org { fields { id: Uuid")),
            Err(Refusal::InvalidField("Org".into(), "id".into()))
        );
        for replacement in ["member: Member", "org: Note", "org: Catalog", "org: Member", "org: Membership"] {
            assert_eq!(
                verdict(&BASE.replace("org: Org; body: Text; catalog", &format!("{replacement}; body: Text; catalog"))),
                Err(Refusal::InvalidField("Note".into(), "org".into()))
            );
        }
        let mut s = spec(BASE);
        s.resources.iter_mut().find(|r| r.name == "Note").unwrap().fields.iter_mut().find(|f| f.name == "org").unwrap().ty.nullable = true;
        assert_eq!(validate(&s, &model()), Err(Refusal::InvalidField("Note".into(), "org".into())));
        let mut m = model();
        m.classes.iter_mut().find(|(n, _)| n == "Note").unwrap().1 = Class::Scoped { owner: "id".into() };
        assert_eq!(validate(&spec(BASE), &m), Err(Refusal::InvalidField("Note".into(), "id".into())));
    }

    #[test]
    fn invalid_reference_directions_and_opaque_identity_refused() {
        for target in ["Note", "Org", "Membership", "Member"] {
            let s = BASE.replace(
                "resource Catalog { fields { id: Id; name: Text }",
                &format!("resource Catalog {{ fields {{ id: Id; name: Text; foreign: {target} }}"),
            );
            assert_eq!(verdict(&s), Err(Refusal::ForbiddenReference(Edge { from: "Catalog".into(), field: "foreign".into(), to: target.into() })));
        }
        assert!(matches!(verdict(&BASE.replace("note: Note", "note: Membership")), Err(Refusal::ForbiddenReference(_))));
        let mut s = spec(BASE);
        s.resources.iter_mut().find(|r| r.name == "Comment").unwrap().fields.iter_mut().find(|f| f.name == "note").unwrap().ty.id_of = true;
        assert!(matches!(validate(&s, &model()), Err(Refusal::ForbiddenReference(_))));
    }

    #[test]
    fn metadata_and_scoped_create_refused_without_runtime_stamp() {
        for (needle, replacement, expected) in [
            (
                "rows read when member = actor",
                "rows read when member = actor\n expose create { allow true; fields member, org, active }",
                Refusal::MetadataMutation("Membership".into()),
            ),
            (
                "body: Text; catalog: Catalog } rows read when true",
                "body: Text; catalog: Catalog } rows read when true\n expose create { allow true; fields org, body, catalog }",
                Refusal::OwnerMutation("Note".into()),
            ),
        ] {
            assert_eq!(verdict(&BASE.replace(needle, replacement)), Err(expected));
        }
    }

    #[test]
    fn effects_and_owner_transitions_cannot_bypass_protection() {
        use crate::ast::{Expr, Transition};
        let mut s = spec(BASE);
        let sp = crate::diag::Span::default();
        let t = Transition {
            name: "change".into(),
            input: vec![],
            patch: vec![],
            expect: vec![],
            from: Expr::Bool(true, sp),
            to: vec![],
            delete: false,
            allow: Expr::Bool(true, sp),
            repeat: None,
            effects: vec![],
            requires: vec![],
            span: sp,
        };
        let idx = s.resources.iter().position(|r| r.name == "Note").unwrap();
        s.resources[idx].transitions.push(t.clone());
        s.resources[idx].transitions[0].patch.push(("org".into(), sp));
        assert_eq!(validate(&s, &model()), Err(Refusal::OwnerMutation("Note".into())));
        s.resources[idx].transitions[0] = t.clone();
        s.resources[idx].transitions[0].to.push(("org".into(), Expr::Null(sp)));
        assert_eq!(validate(&s, &model()), Err(Refusal::OwnerMutation("Note".into())));
        for effect in [
            Effect::Create { resource: "Membership".into(), when: None, values: vec![], span: sp },
            Effect::Update { resource: "Membership".into(), max_rows: None, when: None, matches: vec![], values: vec![], span: sp },
            Effect::Delete { resource: "Membership".into(), max_rows: None, when: None, matches: vec![], span: sp },
        ] {
            s.resources[idx].transitions[0] = t.clone();
            s.resources[idx].transitions[0].effects.push(effect);
            assert_eq!(validate(&s, &model()), Err(Refusal::MetadataMutation("Membership".into())));
        }
        s.resources[idx].transitions[0] = t;
        s.resources[idx].transitions[0].effects.push(Effect::Update {
            resource: "Comment".into(),
            max_rows: None,
            when: None,
            matches: vec![],
            values: vec![("org".into(), Expr::Null(sp))],
            span: sp,
        });
        assert_eq!(validate(&s, &model()), Err(Refusal::OwnerMutation("Comment".into())));
    }

    #[test]
    fn direct_compose_and_worker_shapes_refused() {
        use crate::ast::{ExposeCompose, Extension};
        let mut s = spec(BASE);
        let sp = crate::diag::Span::default();
        let idx = s.resources.iter().position(|r| r.name == "Note").unwrap();
        s.resources[idx].expose_compose = Some(ExposeCompose {
            bulk: Some(1),
            same_scope: None,
            transitions: vec![],
            creates: vec![("Membership".into(), vec![], sp)],
            self_row: None,
            span: sp,
        });
        assert_eq!(validate(&s, &model()), Err(Refusal::MetadataMutation("Membership".into())));
        s.resources[idx].expose_compose = None;
        s.operations.push(Extension {
            kind: "read".into(),
            name: "op".into(),
            input: vec![],
            output: vec![],
            access: vec![],
            effect: "none".into(),
            deadline_ms: None,
            implementation: "".into(),
            allow: None,
            native_keyed: None,
            internal: false,
            chunk: vec![],
            max_chunks: None,
            max_bytes: None,
            priority: None,
            queue: None,
            workflow: None,
            requires: vec![],
            span: sp,
        });
        assert_eq!(validate(&s, &model()), Err(Refusal::UnsupportedWorker("operations".into())));
    }
}
