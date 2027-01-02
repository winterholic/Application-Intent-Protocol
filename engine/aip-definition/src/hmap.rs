//! H 리터럴을 A와 같은 AST로 옮긴다. 정책 식·타입 문자열은 A의 parser를 그대로 쓴다.
use crate::ast::*;
use crate::diag::{Diag, Span};
use crate::hlit::Lit;
use crate::parser::{
    parse_aggregate_release_call_str, parse_assignments_str, parse_binding_str, parse_duration_str, parse_expr_str, parse_type_str, parse_window_str,
    parse_workflow_duration_str, required_transition_parts,
};
use std::collections::BTreeSet;

type R<T> = Result<T, Diag>;
type Obj<'a> = &'a [(String, Lit, Span)];

fn obj<'a>(l: &'a Lit, sp: Span, what: &str) -> R<Obj<'a>> {
    match l {
        Lit::Obj(v) => Ok(v),
        _ => Err(Diag::new("DEF.H_SHAPE", format!("{what}는 객체여야 함"), sp)),
    }
}
fn s<'a>(l: &'a Lit, sp: Span, what: &str) -> R<&'a str> {
    match l {
        Lit::Str(v) => Ok(v),
        _ => Err(Diag::new("DEF.H_SHAPE", format!("{what}는 문자열이어야 함"), sp)),
    }
}
fn int(l: &Lit, sp: Span, what: &str) -> R<i64> {
    match l {
        Lit::Int(v) => Ok(*v),
        _ => Err(Diag::new("DEF.H_SHAPE", format!("{what}는 정수여야 함"), sp)),
    }
}
fn boolean(l: &Lit, sp: Span, what: &str) -> R<bool> {
    match l {
        Lit::Bool(v) => Ok(*v),
        _ => Err(Diag::new("DEF.H_SHAPE", format!("{what}는 bool이어야 함"), sp)),
    }
}
fn strs(l: &Lit, sp: Span, what: &str) -> R<Vec<(String, Span)>> {
    match l {
        Lit::Arr(v) => v.iter().map(|(x, xs)| s(x, *xs, what).map(|t| (t.to_string(), *xs))).collect(),
        _ => Err(Diag::new("DEF.H_SHAPE", format!("{what}는 문자열 배열이어야 함"), sp)),
    }
}
/// 모르는 키를 조용히 무시하지 않는다(SY-6).
fn keys(o: Obj, allowed: &[&str], what: &str) -> R<()> {
    for (k, _, sp) in o {
        if !allowed.contains(&k.as_str()) {
            return Err(Diag::new("DEF.UNKNOWN_KEY", format!("{what}에 알 수 없는 키 `{k}`"), *sp)
                .with_help(format!("`{what}` accepts: {}.", allowed.join(", "))));
        }
    }
    Ok(())
}
fn get<'a>(o: Obj<'a>, k: &str) -> Option<(&'a Lit, Span)> {
    o.iter().find(|x| x.0 == k).map(|x| (&x.1, x.2))
}
fn req<'a>(o: Obj<'a>, k: &str, sp: Span, what: &str) -> R<(&'a Lit, Span)> {
    get(o, k).ok_or_else(|| Diag::new("DEF.MISSING_ITEM", format!("{what}에 `{k}` 필요"), sp))
}
fn params(l: &Lit, sp: Span) -> R<Params> {
    obj(l, sp, "params")?.iter().map(|(k, v, vs)| Ok((k.clone(), parse_type_str(s(v, *vs, "타입")?, inner(*vs))?))).collect()
}
/// 문자열 값의 span은 여는 따옴표 위치다. 식 오류 위치는 따옴표 다음 글자부터 센다.
fn inner(sp: Span) -> Span {
    Span { line: sp.line, col: sp.col + 1 }
}
fn expr(l: &Lit, sp: Span, what: &str) -> R<Expr> {
    parse_expr_str(s(l, sp, what)?, inner(sp))
}

pub fn to_spec(root: &Lit, sp: Span) -> R<Spec> {
    let o = obj(root, sp, "define 인자")?;
    keys(o, &["enums", "actor", "predicates", "access", "limits", "budgets", "resources", "operations", "errors"], "define")?;
    let mut spec = Spec::default();
    if let Some((e, es)) = get(o, "enums") {
        for (n, v, vs) in obj(e, es, "enums")? {
            let variants = strs(v, *vs, "enum 값")?.into_iter().map(|x| x.0).collect();
            spec.enums.push(EnumDecl { name: n.clone(), variants, span: *vs });
        }
    }
    if let Some((e, es)) = get(o, "errors") {
        for (n, v, vs) in obj(e, es, "errors")? {
            spec.errors.push(ErrorDecl { name: n.clone(), message: s(v, *vs, "error 메시지")?.to_string(), span: *vs });
        }
    }
    if let Some((a, asp)) = get(o, "actor") {
        spec.actor = Some((s(a, asp, "actor")?.to_string(), asp));
    }
    if let Some((p, ps)) = get(o, "predicates") {
        for (n, v, vs) in obj(p, ps, "predicates")? {
            let po = obj(v, *vs, "predicate")?;
            keys(po, &["params", "body"], "predicate")?;
            let (pl, pls) = req(po, "params", *vs, "predicate")?;
            let (b, bs) = req(po, "body", *vs, "predicate")?;
            spec.predicates.push(Predicate { name: n.clone(), params: params(pl, pls)?, body: expr(b, bs, "body")?, span: *vs });
        }
    }
    if let Some((a, asp)) = get(o, "access") {
        for (n, v, vs) in obj(a, asp, "access")? {
            let ao = obj(v, *vs, "access")?;
            keys(ao, &["params", "guard", "totalOfVisible"], "access")?;
            let (ps, body) = match (get(ao, "totalOfVisible"), get(ao, "guard")) {
                (Some((t, ts)), None) => {
                    if let Some((_, ps)) = get(ao, "params") {
                        return Err(Diag::new("DEF.H_SHAPE", "totalOfVisible access에는 params를 쓸 수 없음", ps));
                    }
                    (vec![], AccessBody::TotalOfVisible(s(t, ts, "totalOfVisible")?.to_string(), ts))
                }
                (None, Some((g, gs))) => {
                    let ps = match get(ao, "params") {
                        Some((pl, pls)) => params(pl, pls)?,
                        None => vec![],
                    };
                    (ps, AccessBody::Guard(expr(g, gs, "guard")?))
                }
                _ => return Err(Diag::new("DEF.H_SHAPE", "access는 totalOfVisible 또는 guard 중 하나", *vs)),
            };
            spec.accesses.push(Access { name: n.clone(), params: ps, body, span: *vs });
        }
    }
    if let Some((l, ls)) = get(o, "limits") {
        for (n, v, vs) in obj(l, ls, "limits")? {
            let lo = obj(v, *vs, "limit")?;
            keys(lo, &["on", "atMost", "where"], "limit")?;
            let (on, ons) = req(lo, "on", *vs, "limit")?;
            let (am, ams) = req(lo, "atMost", *vs, "limit")?;
            let (w, ws) = req(lo, "where", *vs, "limit")?;
            spec.limits.push(Limit {
                name: n.clone(),
                on: s(on, ons, "on")?.to_string(),
                at_most: int(am, ams, "atMost")?,
                cond: expr(w, ws, "where")?,
                span: *vs,
            });
        }
    }
    if let Some((b, bs)) = get(o, "budgets") {
        for (n, v, vs) in obj(b, bs, "budgets")? {
            spec.budgets.push(BudgetPreset { name: n.clone(), budget: budget_obj(obj(v, *vs, "budget")?, *vs)?, span: *vs });
        }
    }
    let (rs, rss) = req(o, "resources", sp, "define")?;
    for (n, v, vs) in obj(rs, rss, "resources")? {
        spec.resources.push(resource(n, v, *vs)?);
    }
    if let Some((operations, os)) = get(o, "operations") {
        for (name, value, span) in obj(operations, os, "operations")? {
            spec.operations.push(extension(name, value, *span, true)?);
        }
    }
    Ok(spec)
}

/// The keys of a budget object, also the body of a preset (`use` only appears in a read that names one).
fn budget_obj(bo: Obj, xs: Span) -> R<Budget> {
    let mut allowed = vec!["rows", "depth", "deadline", "cost", "offset", "cursor", "nullableCursor", "booleanFilter", "windowRows"];
    if get(bo, "use").is_some() {
        allowed.push("use");
    }
    keys(bo, &allowed, "budget")?;
    let mut b = Budget { span: xs, ..Default::default() };
    if let Some((v, vs)) = get(bo, "rows") {
        b.rows = Some(int(v, vs, "rows")?);
    }
    if let Some((v, vs)) = get(bo, "depth") {
        b.depth = Some(int(v, vs, "depth")?);
    }
    if let Some((v, vs)) = get(bo, "deadline") {
        b.deadline_ms = Some(parse_duration_str(s(v, vs, "deadline")?, inner(vs))?);
    }
    if let Some((v, vs)) = get(bo, "cost") {
        b.cost = Some(int(v, vs, "cost")?);
    }
    if let Some((v, vs)) = get(bo, "offset") {
        b.offset = Some(int(v, vs, "offset")?);
    }
    if let Some((v, vs)) = get(bo, "cursor") {
        b.cursor = boolean(v, vs, "cursor")?;
    }
    if let Some((v, vs)) = get(bo, "nullableCursor") {
        b.nullable_cursor = boolean(v, vs, "nullableCursor")?;
    }
    if let Some((v, vs)) = get(bo, "booleanFilter") {
        b.boolean_filter = boolean(v, vs, "booleanFilter")?;
    }
    if let Some((v, vs)) = get(bo, "windowRows") {
        b.window_rows = Some(int(v, vs, "windowRows")?);
    }
    Ok(b)
}

fn apply_of(transition: String, eo: Obj, span: Span) -> R<ExposeApply> {
    Ok(ExposeApply {
        transition,
        targets: match get(eo, "target") {
            Some((t, ts)) => strs(t, ts, "target")?,
            None => vec![],
        },
        bulk: get(eo, "bulkMaxRows").map(|(b, bs)| int(b, bs, "bulkMaxRows")).transpose()?,
        target_access: get(eo, "targetAccess").map(|(v, vs)| s(v, vs, "targetAccess").map(str::to_owned)).transpose()?,
        same_scope: get(eo, "sameScope").map(|(v, vs)| expr(v, vs, "sameScope")).transpose()?,
        internal: get(eo, "internal").map(|(v, vs)| boolean(v, vs, "internal")).transpose()?.unwrap_or(false),
        span,
    })
}

fn resource(name: &str, l: &Lit, span: Span) -> R<Resource> {
    let o = obj(l, span, "resource")?;
    keys(
        o,
        &[
            "fields",
            "rows",
            "fieldRead",
            "read",
            "aggregates",
            "transitions",
            "unique",
            "checks",
            "invariants",
            "extensions",
            "docs",
            "exposeAggregate",
            "exposeApply",
            "exposeApplyGroups",
            "exposeCreate",
            "exposeCompose",
            "exposeUpsert",
        ],
        "resource",
    )?;
    let mut r = Resource { name: name.to_string(), span, ..Default::default() };
    if let Some((f, fs)) = get(o, "fields") {
        for (n, v, vs) in obj(f, fs, "fields")? {
            r.fields.push(Field { name: n.clone(), ty: parse_type_str(s(v, *vs, "필드 타입")?, inner(*vs))?, on_delete: None, span: *vs });
        }
    }
    if let Some((e, es)) = get(o, "rows") {
        r.row_read = Some(expr(e, es, "rows")?);
    }
    if let Some((f, fs)) = get(o, "fieldRead") {
        for (n, v, vs) in obj(f, fs, "fieldRead")? {
            r.field_read.push((n.clone(), expr(v, *vs, "fieldRead")?, *vs));
        }
    }
    if let Some((rd, rds)) = get(o, "read") {
        let ro = obj(rd, rds, "read")?;
        keys(
            ro,
            &[
                "select",
                "refIds",
                "filter",
                "sort",
                "traverse",
                "budget",
                "report",
                "reportSum",
                "reportFilter",
                "window",
                "relationFilter",
                "relationSort",
            ],
            "read",
        )?;
        let mut e = ExposeRead { span: rds, ..Default::default() };
        if let Some((x, xs)) = get(ro, "select") {
            e.select = strs(x, xs, "select")?;
        }
        if let Some((x, xs)) = get(ro, "refIds") {
            e.ref_ids = strs(x, xs, "refIds")?;
        }
        if let Some((x, xs)) = get(ro, "report") {
            e.report = strs(x, xs, "report")?;
            if e.report.is_empty() {
                return Err(Diag::new("DEF.H_SHAPE", "report requires dimensions", xs));
            }
        }
        if let Some((x, xs)) = get(ro, "reportSum") {
            e.report_sum = Some((s(x, xs, "reportSum")?.to_string(), xs));
        }
        if let Some((x, xs)) = get(ro, "reportFilter") {
            e.report_filter = strs(x, xs, "reportFilter")?;
            if e.report_filter.is_empty() {
                return Err(Diag::new("DEF.MISSING_ITEM", "reportFilter requires at least one direct filter", xs));
            }
        }
        if let Some((x, xs)) = get(ro, "window") {
            for (name, v, vs) in obj(x, xs, "window")? {
                e.windows.push(parse_window_str(name, s(v, *vs, "window")?, inner(*vs))?);
            }
        }
        if let Some((x, xs)) = get(ro, "relationFilter") {
            e.relation_filter = strs(x, xs, "relationFilter")?;
        }
        if let Some((x, xs)) = get(ro, "relationSort") {
            e.relation_sort = strs(x, xs, "relationSort")?;
        }
        if let Some((x, xs)) = get(ro, "filter") {
            for (f, fsp) in strs(x, xs, "filter")? {
                let (a, b) = f.split_once('.').ok_or_else(|| Diag::new("DEF.H_SHAPE", "filter는 `필드.연산`", fsp))?;
                e.filter.push((a.to_string(), b.to_string(), fsp));
            }
        }
        if let Some((x, xs)) = get(ro, "sort") {
            e.sort = strs(x, xs, "sort")?;
        }
        if let Some((x, xs)) = get(ro, "traverse") {
            for (rel, tv, ts) in obj(x, xs, "traverse")? {
                let to = obj(tv, *ts, "traverse")?;
                if let Some((v, vs)) = get(to, "via") {
                    keys(to, &["via", "select", "sort", "limit"], "traverse")?;
                    let path = parse_expr_str(s(v, vs, "via")?, inner(vs))?;
                    let (child, via) = match path {
                        Expr::Path(p, _) if p.len() == 2 => (p[0].clone(), p[1].clone()),
                        _ => return Err(Diag::new("DEF.H_SHAPE", "via는 `Child.field`", vs)),
                    };
                    let select = get(to, "select").map(|(v, vs)| strs(v, vs, "select")).transpose()?.unwrap_or_default();
                    let sort = get(to, "sort").map(|(v, vs)| traverse_sort(v, vs)).transpose()?;
                    let limit = get(to, "limit").map(|(v, vs)| int(v, vs, "limit")).transpose()?;
                    e.traverse_many.push(TraverseMany { name: rel.clone(), child, via, select, sort, limit, span: *ts });
                } else {
                    keys(to, &["select"], "traverse")?;
                    let (sel, sels) = req(to, "select", *ts, "traverse")?;
                    e.traverse.push((rel.clone(), strs(sel, sels, "select")?, *ts));
                }
            }
        }
        if let Some((x, xs)) = get(ro, "budget") {
            match x {
                // `"budget": "Name"` or `{ "use": "Name", "rows": 50 }` refer to a top-level preset.
                Lit::Str(name) => {
                    e.budget_ref = Some(BudgetRef { name: name.clone(), overrides: Budget { span: xs, ..Default::default() }, span: xs })
                }
                _ => {
                    let bo = obj(x, xs, "budget")?;
                    match get(bo, "use") {
                        Some((u, us)) => {
                            let name = s(u, us, "use")?.to_string();
                            e.budget_ref = Some(BudgetRef { name, overrides: budget_obj(bo, xs)?, span: xs });
                        }
                        None => e.budget = Some(budget_obj(bo, xs)?),
                    }
                }
            }
        }
        r.expose_read = Some(e);
    }
    if let Some((x, xs)) = get(o, "exposeApply") {
        for (n, v, vs) in obj(x, xs, "exposeApply")? {
            let eo = obj(v, *vs, "exposeApply")?;
            keys(eo, &["target", "bulkMaxRows", "targetAccess", "sameScope", "internal"], "exposeApply")?;
            r.expose_apply.push(apply_of(n.clone(), eo, *vs)?);
        }
    }
    // One block for several transitions; `preset::expand` makes it the same as one `exposeApply` entry each.
    if let Some((x, xs)) = get(o, "exposeApplyGroups") {
        let Lit::Arr(groups) = x else { return Err(Diag::new("DEF.H_SHAPE", "exposeApplyGroups는 객체 배열이어야 함", xs)) };
        for (g, gs) in groups {
            let eo = obj(g, *gs, "exposeApplyGroups")?;
            keys(eo, &["transitions", "target", "bulkMaxRows", "targetAccess", "sameScope", "internal"], "exposeApplyGroups")?;
            let (t, ts) = req(eo, "transitions", *gs, "exposeApplyGroups")?;
            let transitions = strs(t, ts, "transitions")?;
            if transitions.len() < 2 {
                return Err(Diag::new("DEF.H_SHAPE", "exposeApplyGroups의 transitions에는 이름 둘 이상 필요(하나면 exposeApply를 씀)", ts));
            }
            let template = apply_of(transitions[0].0.clone(), eo, *gs)?;
            r.expose_apply_groups.push(ExposeApplyGroup { transitions, template });
        }
    }
    if let Some((x, xs)) = get(o, "exposeCreate") {
        let eo = obj(x, xs, "exposeCreate")?;
        keys(eo, &["allow", "fields"], "exposeCreate")?;
        r.expose_create = Some(ExposeCreate {
            allow: get(eo, "allow").map(|(v, vs)| expr(v, vs, "allow")).transpose()?,
            fields: get(eo, "fields").map(|(v, vs)| strs(v, vs, "fields")).transpose()?.unwrap_or_default(),
            span: xs,
        });
    }
    if let Some((x, xs)) = get(o, "exposeCompose") {
        let eo = obj(x, xs, "exposeCompose")?;
        keys(eo, &["bulkMaxRows", "sameScope", "transitions", "creates", "selfRow"], "exposeCompose")?;
        let mut creates = vec![];
        if let Some((x, xs)) = get(eo, "creates") {
            for (name, sources, span) in obj(x, xs, "creates")? {
                let sources = strs(sources, *span, "create sources")?;
                if sources.is_empty() {
                    return Err(Diag::new("DEF.H_SHAPE", "create sources에는 출처 하나 이상 필요", *span));
                }
                let sources = sources.into_iter().map(|(source, sp)| parse_expr_str(&source, inner(sp))).collect::<R<Vec<_>>>()?;
                creates.push((name.clone(), sources, *span));
            }
        }
        let self_row = get(eo, "selfRow")
            .map(|(v, vs)| {
                let raw = s(v, vs, "selfRow")?;
                match raw.split_whitespace().collect::<Vec<_>>().as_slice() {
                    [field, "by", scope] => Ok((field.to_string(), scope.to_string(), vs)),
                    _ => Err(Diag::new("DEF.H_SHAPE", "selfRow는 `<actor 참조 필드> by <범위 필드>`", vs)),
                }
            })
            .transpose()?;
        r.expose_compose = Some(ExposeCompose {
            bulk: get(eo, "bulkMaxRows").map(|(v, vs)| int(v, vs, "bulkMaxRows")).transpose()?,
            same_scope: get(eo, "sameScope").map(|(v, vs)| expr(v, vs, "sameScope")).transpose()?,
            transitions: get(eo, "transitions").map(|(v, vs)| strs(v, vs, "transitions")).transpose()?.unwrap_or_default(),
            creates,
            self_row,
            span: xs,
        });
    }
    if let Some((x, xs)) = get(o, "exposeUpsert") {
        let eo = obj(x, xs, "exposeUpsert")?;
        keys(eo, &["key", "onConflict"], "exposeUpsert")?;
        r.expose_upsert = Some(ExposeUpsert {
            key: get(eo, "key").map(|(v, vs)| strs(v, vs, "key")).transpose()?.unwrap_or_default(),
            on_conflict: get(eo, "onConflict").map(|(v, vs)| s(v, vs, "onConflict").map(|name| (name.to_owned(), vs))).transpose()?,
            span: xs,
        });
    }
    if let Some((x, xs)) = get(o, "exposeAggregate") {
        r.expose_aggregates = strs(x, xs, "exposeAggregate")?;
    }
    if let Some((x, xs)) = get(o, "aggregates") {
        for (n, v, vs) in obj(x, xs, "aggregates")? {
            r.aggregates.push(aggregate(n, v, *vs)?);
        }
    }
    if let Some((x, xs)) = get(o, "transitions") {
        for (n, v, vs) in obj(x, xs, "transitions")? {
            let to = obj(v, *vs, "transition")?;
            keys(to, &["from", "to", "delete", "input", "patch", "expect", "allow", "repeat", "effects", "require"], "transition")?;
            let names = |key| get(to, key).map(|(v, vs)| strs(v, vs, key)).transpose().map(|v| v.unwrap_or_default());
            let patch = names("patch")?;
            let assigns = get(to, "to").map(|(v, vs)| parse_assignments_str(s(v, vs, "to")?, inner(vs))).transpose()?.unwrap_or_default();
            let delete = get(to, "delete").map(|(v, vs)| boolean(v, vs, "delete")).transpose()?.unwrap_or(false);
            let ((f, fs), (a, asp)) =
                required_transition_parts(n, get(to, "from"), get(to, "allow"), delete || !patch.is_empty() || !assigns.is_empty(), *vs).map_err(
                    |d| {
                        d.with_help(
                            "H object: `from` and `allow` are explicit policy strings; use `from: \"true\"` for an unconditional source guard.",
                        )
                    },
                )?;
            r.transitions.push(Transition {
                name: n.clone(),
                input: match get(to, "input") {
                    Some((p, ps)) => params(p, ps)?,
                    None => vec![],
                },
                patch,
                expect: names("expect")?,
                from: expr(f, fs, "from")?,
                to: assigns,
                delete,
                allow: expr(a, asp, "allow")?,
                repeat: get(to, "repeat").map(|(v, vs)| s(v, vs, "repeat").map(|x| (x.to_string(), vs))).transpose()?,
                effects: match get(to, "effects") {
                    Some((Lit::Arr(effects), _)) => effects.iter().map(|(effect, span)| transition_effect(effect, *span)).collect::<R<_>>()?,
                    Some((_, span)) => return Err(Diag::new("DEF.H_SHAPE", "effects는 배열", span)),
                    None => vec![],
                },
                requires: requires(to)?,
                span: *vs,
            });
        }
    }
    if let Some((x, xs)) = get(o, "unique") {
        match x {
            Lit::Arr(groups) => {
                for (group, span) in groups {
                    let columns = strs(group, *span, "unique 필드")?;
                    if columns.is_empty() {
                        return Err(Diag::new("DEF.H_SHAPE", "unique에는 필드 하나 이상 필요", *span));
                    }
                    r.uniques.push((columns, *span));
                }
            }
            _ => return Err(Diag::new("DEF.H_SHAPE", "unique는 필드 배열의 배열", xs)),
        }
    }
    if let Some((x, xs)) = get(o, "checks") {
        for (name, condition, span) in obj(x, xs, "checks")? {
            r.checks.push((name.clone(), expr(condition, *span, "check")?, *span));
        }
    }
    if let Some((x, xs)) = get(o, "invariants") {
        for (inv, isp) in strs(x, xs, "invariants")? {
            match inv.split_whitespace().collect::<Vec<_>>()[..] {
                [n, "per", f] => r.invariants.push((n.to_string(), f.to_string(), isp)),
                [n, "per", f, "deferred"] => {
                    r.invariants.push((n.to_string(), f.to_string(), isp));
                    r.deferred_invariants.push(n.to_string());
                }
                _ => return Err(Diag::new("DEF.H_SHAPE", "invariant 문자열은 `<이름> per <필드> [deferred]`", isp)),
            }
        }
    }
    if let Some((x, xs)) = get(o, "extensions") {
        for (n, v, vs) in obj(x, xs, "extensions")? {
            r.extensions.push(extension(n, v, *vs, false)?);
        }
    }
    if let Some((x, xs)) = get(o, "docs") {
        let d = obj(x, xs, "docs")?;
        keys(d, &["summary", "visibility"], "docs")?;
        let mut docs = Docs { summary: None, visibility: None, span: xs };
        if let Some((v, vs)) = get(d, "summary") {
            docs.summary = Some(s(v, vs, "summary")?.to_string());
        }
        if let Some((v, vs)) = get(d, "visibility") {
            docs.visibility = Some(s(v, vs, "visibility")?.to_string());
        }
        r.docs = Some(docs);
    }
    Ok(r)
}

/// `"require": [{"when": "condition", "else": "ERROR_NAME"}]`, in declaration order.
fn requires(o: Obj) -> R<Vec<Require>> {
    let Some((items, isp)) = get(o, "require") else { return Ok(vec![]) };
    let Lit::Arr(items) = items else { return Err(Diag::new("DEF.H_SHAPE", "require는 {when, else} 객체의 배열", isp)) };
    items
        .iter()
        .map(|(item, sp)| {
            let ro = obj(item, *sp, "require 항목")?;
            keys(ro, &["when", "else"], "require")?;
            let (w, ws) = req(ro, "when", *sp, "require")?;
            let (e, es) = req(ro, "else", *sp, "require")?;
            Ok(Require { cond: expr(w, ws, "when")?, error: s(e, es, "else")?.to_string(), error_span: es, span: *sp })
        })
        .collect()
}

fn traverse_sort(value: &Lit, span: Span) -> R<(String, bool, Span)> {
    let raw = s(value, span, "sort")?;
    let parts: Vec<_> = raw.split_whitespace().collect();
    let (field, desc) = match parts.as_slice() {
        [field] | [field, "asc"] => (*field, false),
        [field, "desc"] => (*field, true),
        _ => return Err(Diag::new("DEF.H_SHAPE", "sort는 `field [asc|desc]`", span)),
    };
    match parse_expr_str(field, inner(span))? {
        Expr::Path(p, _) if p.len() == 1 => Ok((p[0].clone(), desc, span)),
        _ => Err(Diag::new("DEF.H_SHAPE", "sort에는 필드 하나만 허용", span)),
    }
}

fn aggregate(name: &str, l: &Lit, span: Span) -> R<Aggregate> {
    let o = obj(l, span, "aggregate")?;
    keys(o, &["type", "input", "source", "sourceAccess", "groupKey", "where", "callerFilter", "rowOutput", "release"], "aggregate")?;
    let (t, ts) = req(o, "type", span, "aggregate")?;
    let opt = |k: &str| -> R<Option<String>> { get(o, k).map(|(v, vs)| s(v, vs, k).map(str::to_string)).transpose() };
    let source_access = match get(o, "sourceAccess") {
        None => None,
        Some((v, vs)) => Some(match parse_expr_str(s(v, vs, "sourceAccess")?, inner(vs))? {
            Expr::Path(p, _) if p.len() == 1 => AccessRef::Name(p[0].clone()),
            Expr::Call(n, args, _) => AccessRef::Call(n, args),
            _ => return Err(Diag::new("DEF.H_SHAPE", "sourceAccess는 이름 또는 호출", vs)),
        }),
    };
    Ok(Aggregate {
        name: name.to_string(),
        ty: parse_type_str(s(t, ts, "type")?, inner(ts))?,
        input: match get(o, "input") {
            Some((p, ps)) => params(p, ps)?,
            None => vec![],
        },
        source: opt("source")?,
        source_access,
        group_key: opt("groupKey")?,
        where_: get(o, "where").map(|(v, vs)| expr(v, vs, "where")).transpose()?,
        caller_filter: opt("callerFilter")?,
        row_output: opt("rowOutput")?,
        release: get(o, "release")
            .map(|(v, vs)| {
                let release = s(v, vs, "release")?;
                if release.contains('(') {
                    parse_aggregate_release_call_str(release, inner(vs))
                } else {
                    Ok(release.to_string())
                }
            })
            .transpose()?,
        span,
    })
}

fn effect_values(value: &Lit, span: Span, what: &str) -> R<Vec<(String, Expr)>> {
    obj(value, span, what)?.iter().map(|(name, value, span)| Ok((name.clone(), expr(value, *span, what)?))).collect()
}

fn transition_effect(value: &Lit, span: Span) -> R<Effect> {
    let eo = obj(value, span, "effect")?;
    if ["create", "update", "delete", "notify"].iter().filter(|key| get(eo, key).is_some()).count() != 1 {
        return Err(Diag::new("DEF.H_SHAPE", "effect는 create/update/delete/notify 중 하나", span));
    }
    // BIZ-01: `when` is allowed on every effect kind.
    let when = get(eo, "when").map(|(condition, cs)| expr(condition, cs, "when")).transpose()?;
    if let Some((target, ts)) = get(eo, "create") {
        keys(eo, &["create", "when", "values"], "create effect")?;
        let (values, vs) = req(eo, "values", span, "create effect")?;
        Ok(Effect::Create { resource: s(target, ts, "create")?.to_string(), when, values: effect_values(values, vs, "values")?, span })
    } else if let Some((target, ts)) = get(eo, "update") {
        keys(eo, &["update", "when", "where", "values", "many", "maxRows"], "update effect")?;
        let max_rows = match (get(eo, "many"), get(eo, "maxRows")) {
            (None, None) => None,
            (Some((Lit::Bool(true), _)), Some((n, ns))) => Some(int(n, ns, "maxRows")?),
            _ => return Err(Diag::new("DEF.H_SHAPE", "many update에는 many:true와 maxRows가 함께 필요", span)),
        };
        let (matches, ms) = req(eo, "where", span, "update effect")?;
        let (values, vs) = req(eo, "values", span, "update effect")?;
        Ok(Effect::Update {
            resource: s(target, ts, "update")?.to_string(),
            max_rows,
            when,
            matches: effect_values(matches, ms, "where")?,
            values: effect_values(values, vs, "values")?,
            span,
        })
    } else if let Some((target, ts)) = get(eo, "delete") {
        keys(eo, &["delete", "when", "where", "many", "maxRows"], "delete effect")?;
        let max_rows = match (get(eo, "many"), get(eo, "maxRows")) {
            (None, None) => None,
            (Some((Lit::Bool(true), _)), Some((n, ns))) => Some(int(n, ns, "maxRows")?),
            _ => return Err(Diag::new("DEF.H_SHAPE", "many delete에는 many:true와 maxRows가 함께 필요", span)),
        };
        let (matches, ms) = req(eo, "where", span, "delete effect")?;
        Ok(Effect::Delete { resource: s(target, ts, "delete")?.to_string(), max_rows, when, matches: effect_values(matches, ms, "where")?, span })
    } else {
        keys(eo, &["notify", "when", "topic"], "notify effect")?;
        let (target, ts) = req(eo, "notify", span, "notify effect")?;
        let (topic, ps) = req(eo, "topic", span, "notify effect")?;
        Ok(Effect::Notify { to: expr(target, ts, "notify")?, topic: s(topic, ps, "topic")?.to_string(), when, span })
    }
}

fn extension(name: &str, value: &Lit, span: Span, operation: bool) -> R<Extension> {
    let eo = obj(value, span, "extension")?;
    let mut allowed = vec!["kind", "input", "output", "access", "effect", "deadline", "implementation", "internal"];
    if operation {
        allowed.extend(["allow", "native", "chunk", "maxChunks", "maxBytes", "priority", "queue", "workflow", "require"]);
    }
    keys(eo, &allowed, "extension")?;
    let mut ext = Extension {
        kind: s(req(eo, "kind", span, "extension")?.0, span, "kind")?.to_string(),
        name: name.to_string(),
        input: vec![],
        output: vec![],
        access: vec![],
        effect: String::new(),
        deadline_ms: None,
        implementation: String::new(),
        allow: None,
        native_keyed: None,
        internal: false,
        chunk: vec![],
        max_chunks: None,
        max_bytes: None,
        priority: None,
        queue: None,
        workflow: None,
        requires: if operation { requires(eo)? } else { vec![] },
        span,
    };
    if let Some((p, ps)) = get(eo, "input") {
        ext.input = params(p, ps)?;
    }
    if let Some((p, ps)) = get(eo, "output") {
        ext.output = params(p, ps)?;
    }
    if let Some((p, ps)) = get(eo, "chunk") {
        ext.chunk = params(p, ps)?;
    }
    if let Some((p, ps)) = get(eo, "maxChunks") {
        ext.max_chunks = Some(int(p, ps, "maxChunks")?.max(0) as u64);
    }
    if let Some((p, ps)) = get(eo, "maxBytes") {
        ext.max_bytes = Some(int(p, ps, "maxBytes")?.max(0) as u64);
    }
    if let Some((p, ps)) = get(eo, "access") {
        for (a, asp) in strs(p, ps, "access")? {
            let (rn, an) = a.split_once('.').ok_or_else(|| Diag::new("DEF.H_SHAPE", "access는 `Resource.aggregate`", asp))?;
            ext.access.push((rn.to_string(), an.to_string()));
        }
    }
    if let Some((p, ps)) = get(eo, "effect") {
        ext.effect = s(p, ps, "effect")?.to_string();
    }
    if let Some((p, ps)) = get(eo, "deadline") {
        ext.deadline_ms = Some(parse_duration_str(s(p, ps, "deadline")?, inner(ps))?);
    }
    if let Some((p, ps)) = get(eo, "implementation") {
        ext.implementation = s(p, ps, "implementation")?.to_string();
    }
    if let Some((value, at)) = get(eo, "allow") {
        ext.allow = Some(expr(value, at, "allow")?);
    }
    if let Some((value, at)) = get(eo, "native") {
        if !operation {
            return Err(Diag::new("DEF.UNSUPPORTED", "native plan은 operation에만 허용", at));
        }
        ext.native_keyed = Some(native_keyed(value, at)?);
    }
    if let Some((value, at)) = get(eo, "internal") {
        ext.internal = boolean(value, at, "internal")?;
    }
    if let Some((value, at)) = get(eo, "queue") {
        ext.queue = Some((s(value, at, "queue")?.to_string(), at));
    }
    if let Some((value, at)) = get(eo, "priority") {
        ext.priority = Some((s(value, at, "priority")?.to_string(), at));
    }
    if let Some((value, at)) = get(eo, "workflow") {
        ext.workflow = Some(workflow(value, at)?);
    }
    Ok(ext)
}

fn binding(l: &Lit, sp: Span, what: &str) -> R<Binding> {
    parse_binding_str(s(l, sp, what)?, inner(sp))
}

fn bindings(l: &Lit, sp: Span, what: &str) -> R<Vec<(String, Binding)>> {
    obj(l, sp, what)?.iter().map(|(k, v, vs)| Ok((k.clone(), binding(v, *vs, what)?))).collect()
}

/// H form of the `workflow { ... }` block. Values that name a source (`input.x`, `step.field`, a quoted text, a number, `true`)
/// are strings in the text form's own spelling, so both forms share one reader.
fn workflow(value: &Lit, span: Span) -> R<Workflow> {
    let wo = obj(value, span, "workflow")?;
    keys(wo, &["expire", "failure", "steps", "result"], "workflow")?;
    let mut w = Workflow { expire_ms: None, failure: None, steps: vec![], result: vec![], span };
    if let Some((v, vs)) = get(wo, "expire") {
        w.expire_ms = Some(parse_workflow_duration_str(s(v, vs, "expire")?, inner(vs))?);
    }
    if let Some((v, vs)) = get(wo, "failure") {
        w.failure = Some((s(v, vs, "failure")?.to_string(), vs));
    }
    let (steps, ss) = req(wo, "steps", span, "workflow")?;
    for (name, step, st) in obj(steps, ss, "steps")? {
        let so = obj(step, *st, "workflow step")?;
        keys(so, &["after", "operation", "each", "with", "wait", "payload", "allow", "when", "compensate"], "workflow step")?;
        let mut out = WorkflowStep {
            name: name.clone(),
            after: vec![],
            operation: None,
            each: None,
            with: vec![],
            wait: None,
            payload: vec![],
            allow: None,
            when: None,
            compensate: None,
            span: *st,
        };
        if let Some((v, vs)) = get(so, "after") {
            out.after = strs(v, vs, "after")?;
        }
        if let Some((v, vs)) = get(so, "operation") {
            out.operation = Some((s(v, vs, "operation")?.to_string(), vs));
        }
        if let Some((v, vs)) = get(so, "each") {
            let eo = obj(v, vs, "each")?;
            keys(eo, &["over", "as", "max"], "each")?;
            let (over, os) = req(eo, "over", vs, "each")?;
            let (var, vars) = req(eo, "as", vs, "each")?;
            let (max, ms) = req(eo, "max", vs, "each")?;
            out.each =
                Some(WorkflowEach { over: binding(over, os, "over")?, var: s(var, vars, "as")?.to_string(), max: int(max, ms, "max")?, span: vs });
        }
        if let Some((v, vs)) = get(so, "with") {
            out.with = bindings(v, vs, "with")?;
        }
        if let Some((v, vs)) = get(so, "wait") {
            let wo = obj(v, vs, "wait")?;
            keys(wo, &["signal", "timeout"], "wait")?;
            let (signal, sgs) = req(wo, "signal", vs, "wait")?;
            let (timeout, ts) = req(wo, "timeout", vs, "wait")?;
            out.wait = Some(WorkflowWait {
                signal: s(signal, sgs, "signal")?.to_string(),
                timeout_ms: parse_workflow_duration_str(s(timeout, ts, "timeout")?, inner(ts))?,
                span: vs,
            });
        }
        if let Some((v, vs)) = get(so, "payload") {
            out.payload = params(v, vs)?;
        }
        if let Some((v, vs)) = get(so, "allow") {
            out.allow = Some(expr(v, vs, "allow")?);
        }
        if let Some((v, vs)) = get(so, "when") {
            out.when = Some(expr(v, vs, "when")?);
        }
        if let Some((v, vs)) = get(so, "compensate") {
            let co = obj(v, vs, "compensate")?;
            keys(co, &["operation", "with"], "compensate")?;
            let (operation, os) = req(co, "operation", vs, "compensate")?;
            let with = match get(co, "with") {
                Some((with, ws)) => bindings(with, ws, "with")?,
                None => vec![],
            };
            out.compensate = Some(WorkflowCompensate { operation: (s(operation, os, "operation")?.to_string(), os), with, span: vs });
        }
        w.steps.push(out);
    }
    if let Some((v, vs)) = get(wo, "result") {
        w.result = bindings(v, vs, "result")?;
    }
    Ok(w)
}

fn native_keyed(value: &Lit, span: Span) -> R<NativeKeyed> {
    let no = obj(value, span, "native plan")?;
    keys(no, &["kind", "resource", "keyInput", "keyField", "projections"], "native plan")?;
    let kind = s(req(no, "kind", span, "native plan")?.0, span, "kind")?;
    if kind != "keyed" {
        return Err(Diag::new("DEF.UNSUPPORTED", "native plan kind는 keyed만 허용", span));
    }
    let resource = s(req(no, "resource", span, "native plan")?.0, span, "resource")?.to_string();
    let key_input = s(req(no, "keyInput", span, "native plan")?.0, span, "keyInput")?.to_string();
    let key_field = s(req(no, "keyField", span, "native plan")?.0, span, "keyField")?.to_string();
    let (pl, ps) = req(no, "projections", span, "native plan")?;
    let mut projections = vec![];
    let mut names = BTreeSet::new();
    for (output, value, at) in obj(pl, ps, "projections")? {
        if !names.insert(output.clone()) {
            return Err(Diag::new("DEF.DUPLICATE", format!("native output `{output}` 중복"), *at));
        }
        let po = obj(value, *at, "native projection")?;
        keys(po, &["path", "predicate", "when"], "native projection")?;
        match (get(po, "path"), get(po, "predicate")) {
            (Some((path, path_span)), None) => {
                let mut segments = strs(path, path_span, "path")?.into_iter().map(|x| x.0).collect::<Vec<_>>();
                if segments.is_empty() {
                    return Err(Diag::new("DEF.H_SHAPE", "native path는 비어 있지 않아야 함", path_span));
                }
                let when = get(po, "when").map(|(v, sp)| s(v, sp, "when").map(str::to_owned)).transpose()?;
                projections.push(NativeProjection::Path { output: output.clone(), path: std::mem::take(&mut segments), when, span: *at });
            }
            (None, Some((predicate, predicate_span))) if get(po, "when").is_none() => {
                projections.push(NativeProjection::Predicate {
                    output: output.clone(),
                    predicate: s(predicate, predicate_span, "predicate")?.to_string(),
                    span: *at,
                });
            }
            _ => return Err(Diag::new("DEF.H_SHAPE", "native projection은 path 또는 predicate 중 하나", *at)),
        }
    }
    Ok(NativeKeyed { resource, key_input, key_field, projections, span })
}
