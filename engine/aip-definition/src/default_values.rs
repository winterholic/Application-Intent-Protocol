//! Server-owned field defaults (DEFAULT-01): `default <literal>`, `default now`, `default actor`.
//!
//! This module is a child of `sema` (declared there with `#[path]`) so it can use the analyser's own typing and expression
//! rules instead of a second copy of them. A default is checked exactly like an assignment written by hand: the same literal
//! domains, the same enum lookup, the same integer and text ranges. The runtime consumers are `aip-write/src/defaults.rs`
//! (public `expose create`, bundle, compose and upsert creates) and the compile-time expansion in `effect_create_defaults`
//! below (transition effect `create`, which therefore needs no runtime change on either adapter).
//!
//! Facts: `fields.<f>.default` is `{"lit": v}`, `{"now": true}` or `{"actor": true}`, present only when the field declares a
//! default, so every definition without one keeps identical facts, digests and generated output.
use super::*;

const NOT_ALLOWED: &str = "DEF.DEFAULT_NOT_ALLOWED";
const BAD_DEFAULT: &str = "DEF.BAD_DEFAULT";

/// The hand-written expression a default stands for, so that typing and ranges are the analyser's own.
fn expr_of(default: &FieldDefault) -> Expr {
    let span = default.span;
    match &default.value {
        DefaultValue::Int(n) => Expr::Int(*n, span),
        DefaultValue::Text(s) => Expr::Str(s.clone(), span),
        DefaultValue::Bool(b) => Expr::Bool(*b, span),
        DefaultValue::Variant(name) => Expr::Path(vec![name.clone()], span),
        DefaultValue::Now => Expr::Now(span),
        DefaultValue::Actor => Expr::Path(vec!["actor".into()], span),
    }
}

/// `fields.<f>.default` for the runtime writer.
fn facts_of(default: &FieldDefault) -> Value {
    match &default.value {
        DefaultValue::Int(n) => json!({ "lit": n }),
        DefaultValue::Text(s) => json!({ "lit": s }),
        DefaultValue::Bool(b) => json!({ "lit": b }),
        DefaultValue::Variant(name) => json!({ "lit": name }),
        DefaultValue::Now => json!({ "now": true }),
        DefaultValue::Actor => json!({ "actor": true }),
    }
}

impl Ctx<'_> {
    /// `default` is a property of a resource field. A parameter, input or output type cannot carry one.
    pub(super) fn default_outside_field(&mut self, t: &TypeRef, owner: Option<&str>) {
        if let (Some(default), None) = (&t.default, owner) {
            self.d(NOT_ALLOWED, "default는 resource 필드에만 선언한다", default.span);
        }
    }

    /// Validate one field's `default` and return its facts value. `None` after reporting a diagnostic.
    pub(super) fn field_default_facts(&mut self, r: &Resource, f: &Field, tt: &TT) -> Option<Value> {
        let default = f.ty.default.as_ref()?;
        let span = default.span;
        if f.name == "id" {
            self.d(NOT_ALLOWED, "`id`에는 default를 쓸 수 없음. 기본 키는 서버가 정한다", span);
            return None;
        }
        if f.ty.encrypted.is_some() {
            self.d(NOT_ALLOWED, "encrypted 필드에는 default를 쓸 수 없음", span);
            return None;
        }
        match &default.value {
            DefaultValue::Now if tt.ty != Ty::Time => {
                self.d(BAD_DEFAULT, format!("`default now`는 Time 필드에만 쓸 수 있음, `{}`는 `{}`", f.name, tt.show()), span);
                return None;
            }
            DefaultValue::Actor => {
                let is_actor_ref =
                    matches!((&tt.ty, &self.actor), (Ty::Ref(target), Some(actor)) if target == actor && self.res.contains_key(actor.as_str()));
                if !is_actor_ref || tt.nullable {
                    let actor = self.actor.clone().unwrap_or_default();
                    self.d(
                        BAD_DEFAULT,
                        format!(
                            "`default actor`는 actor resource `{actor}`를 가리키는 null 불가 참조 필드에만 쓸 수 있음, `{}`는 `{}`",
                            f.name,
                            tt.show()
                        ),
                        span,
                    );
                    return None;
                }
            }
            DefaultValue::Variant(word) if word == "null" => {
                self.d(BAD_DEFAULT, "default null은 쓸 수 없음. nullable 필드를 생략하면 null이다", span);
                return None;
            }
            _ => {}
        }
        let expr = expr_of(default);
        let scope = self.base_scope();
        let value = self.expect(&expr, &scope, Some(tt));
        let compatible = match &value {
            Ok((_, vt)) => assignment_compatible(vt, tt),
            Err(_) => false,
        };
        if !compatible {
            let why = match value {
                Err(d) => d.msg,
                Ok((_, vt)) => format!("`{}`는 `{}`에 쓸 수 없음", vt.show(), tt.show()),
            };
            self.d(BAD_DEFAULT, format!("`{}.{}`의 default가 필드 타입과 맞지 않음: {why}", r.name, f.name), span);
            return None;
        }
        // Same literal range rule as an effect assignment (`DEF.BAD_RANGE`).
        self.check_effect_assignment_range("default", &r.name, &f.name, tt, &expr, span);
        Some(facts_of(default))
    }

    /// A transition `create R { .. }` effect may leave out a field that declares a default: the omitted value is the default,
    /// written into the effect exactly as if the definition had spelled it out. Hand-written values win.
    pub(super) fn effect_create_defaults(&mut self, target: &Resource, vals: &mut Map<String, Value>, scope: &Scope) {
        for f in &target.fields {
            let Some(default) = &f.ty.default else { continue };
            if vals.contains_key(&f.name) {
                continue;
            }
            let Some(ft) = self.field_tt(&target.name, &f.name) else { continue };
            // A default that does not check is already reported once on the field itself.
            if let Ok((value, _)) = self.expect(&expr_of(default), scope, Some(&ft)) {
                vals.insert(f.name.clone(), value);
            }
        }
    }
}
