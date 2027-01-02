use crate::ast::*;
use crate::diag::{Diag, Span};
use crate::lexer::{lex, Tok, Token};
use crate::limits::{MAX_AST_DEPTH, MAX_EXPRESSION_DEPTH, MAX_EXPR_NODES};
use std::collections::BTreeSet;

/// 블록 안 같은 키를 두 번 쓰면 거부한다. 뒤 값이 앞 값을 조용히 덮어쓰지 않게 한다(F09).
fn once(seen: &mut BTreeSet<String>, key: &str, sp: Span, what: &str) -> Result<(), Diag> {
    if seen.insert(key.to_string()) {
        Ok(())
    } else {
        Err(Diag::new("DEF.DUPLICATE", format!("{what} 안 `{key}` 중복"), sp))
    }
}

pub struct Parser {
    toks: Vec<Token>,
    pos: usize,
    expression_depth: usize,
    expression_nodes: usize,
}

type R<T> = Result<T, Diag>;

/// All authoring surfaces require explicit guards and at least one action.
/// Keep the missing-item diagnostic and its order independent of surface.
pub(crate) fn required_transition_parts<F, A>(name: &str, from: Option<F>, allow: Option<A>, action: bool, span: Span) -> R<(F, A)> {
    match (from, allow) {
        (Some(from), Some(allow)) if action => Ok((from, allow)),
        (from, allow) => {
            let mut missing = vec![];
            if from.is_none() {
                missing.push("`from`(필수. 조건 없이 허용하려면 `from true`)");
            }
            if allow.is_none() {
                missing.push("`allow`(필수)");
            }
            if !action {
                missing.push("`to`, `patch`, `delete` 중 하나");
            }
            Err(Diag::new(
                "DEF.MISSING_ITEM",
                format!(
                    "transition `{name}`에 빠진 항목: {}. transition에는 from과 allow가 항상 필요하고 to, patch, delete 중 하나가 있어야 함",
                    missing.join(", ")
                ),
                span,
            ))
        }
    }
}

pub fn parse_spec(src: &str, line_base: u32, col_base: u32) -> R<Spec> {
    let mut p = Parser::from_str(src, Span { line: line_base, col: col_base })?;
    p.spec()
}

/// H 형식의 정책 문자열을 A와 같은 식 문법으로 읽는다. 문자열 전체가 식 하나여야 한다.
pub fn parse_expr_str(src: &str, span: Span) -> R<Expr> {
    let mut p = Parser::from_str(src, span)?;
    let e = p.expr()?;
    p.expect_eof()?;
    Ok(e)
}

pub fn parse_type_str(src: &str, span: Span) -> R<TypeRef> {
    let mut p = Parser::from_str(src, span)?;
    let t = p.type_ref()?;
    p.expect_eof()?;
    Ok(t)
}

/// A callable H-form aggregate release uses the textual token rules and consumes
/// the entire string. Only whitespace differences are normalized; the legacy
/// non-call release spellings are not interpreted here.
pub(crate) fn parse_aggregate_release_call_str(src: &str, span: Span) -> R<String> {
    let mut p = Parser::from_str(src, span)?;
    let name = p.ident()?;
    let release = p.aggregate_release_call(name)?;
    p.expect_eof()?;
    if !src.chars().filter(|c| !c.is_whitespace()).eq(release.chars()) {
        return Err(Diag::new("DEF.PARSE_EXPECTED", "집계 release 호출 필요", span));
    }
    Ok(release)
}

pub fn parse_assignments_str(src: &str, span: Span) -> R<Vec<(String, Expr)>> {
    let mut p = Parser::from_str(src, span)?;
    let values = p.assignments()?;
    p.expect_eof()?;
    Ok(values)
}

pub fn parse_window_str(name: &str, src: &str, span: Span) -> R<WindowDecl> {
    let mut p = Parser::from_str(src, span)?;
    let w = p.window_body(name.to_string(), span)?;
    p.expect_eof()?;
    Ok(w)
}

/// H-form workflow duration: the same `90m` or `3 days` spelling as the text form.
pub fn parse_workflow_duration_str(src: &str, span: Span) -> R<u64> {
    let mut p = Parser::from_str(src, span)?;
    let ms = p.workflow_duration()?;
    p.expect_eof()?;
    Ok(ms)
}

/// H-form value source: the same `input.x`, `step.field`, `"text"`, `42`, `true` spelling as the text form.
pub fn parse_binding_str(src: &str, span: Span) -> R<Binding> {
    let mut p = Parser::from_str(src, span)?;
    let b = p.binding()?;
    p.expect_eof()?;
    Ok(b)
}

pub fn parse_duration_str(src: &str, span: Span) -> R<u64> {
    let mut p = Parser::from_str(src, span)?;
    let t = p.next();
    p.expect_eof()?;
    match t.tok {
        Tok::Dur(ms) => Ok(ms),
        _ => Err(Diag::new("DEF.PARSE_EXPECTED", "시간 값(예: 2s) 필요", span)),
    }
}

impl Parser {
    pub fn from_str(src: &str, span: Span) -> R<Parser> {
        Ok(Parser { toks: lex(src, span.line, span.col)?, pos: 0, expression_depth: 0, expression_nodes: 0 })
    }

    fn peek(&self) -> &Tok {
        &self.toks[self.pos].tok
    }
    fn span(&self) -> Span {
        self.toks[self.pos].span
    }
    fn next(&mut self) -> Token {
        let t = self.toks[self.pos].clone();
        if self.pos + 1 < self.toks.len() {
            self.pos += 1;
        }
        t
    }
    fn is_kw(&self, kw: &str) -> bool {
        matches!(self.peek(), Tok::Ident(s) if s == kw)
    }
    fn is_sym(&self, s: &str) -> bool {
        matches!(self.peek(), Tok::Sym(x) if *x == s)
    }
    fn eat_sym(&mut self, s: &str) -> bool {
        if self.is_sym(s) {
            self.next();
            true
        } else {
            false
        }
    }
    fn err<T>(&self, what: &str) -> R<T> {
        Err(Diag::new("DEF.PARSE_EXPECTED", format!("{what} 필요, `{}` 발견", self.peek().show()), self.span()))
    }
    fn expect_sym(&mut self, s: &str) -> R<()> {
        if self.eat_sym(s) {
            Ok(())
        } else {
            self.err(&format!("`{s}`"))
        }
    }
    fn expect_kw(&mut self, kw: &str) -> R<()> {
        if self.is_kw(kw) {
            self.next();
            Ok(())
        } else {
            self.err(&format!("`{kw}`"))
        }
    }
    pub fn expect_eof(&mut self) -> R<()> {
        if *self.peek() == Tok::Eof {
            Ok(())
        } else {
            self.err("입력 끝")
        }
    }
    fn ident(&mut self) -> R<String> {
        match self.peek().clone() {
            Tok::Ident(s) => {
                self.next();
                Ok(s)
            }
            _ => self.err("이름"),
        }
    }
    fn int(&mut self) -> R<i64> {
        match *self.peek() {
            Tok::Int(n) => {
                self.next();
                Ok(n)
            }
            _ => self.err("정수"),
        }
    }
    fn range_bound(&mut self, allow_negative: bool) -> R<i64> {
        // Keep lengths, budgets and Decimal precision unsigned. Integer tokens are
        // nonnegative i64 values, so negating one cannot overflow.
        let negative = allow_negative && self.eat_sym("-");
        let value = self.int()?;
        Ok(if negative { -value } else { value })
    }
    fn dur(&mut self) -> R<u64> {
        match *self.peek() {
            Tok::Dur(n) => {
                self.next();
                Ok(n)
            }
            _ => self.err("시간 값"),
        }
    }
    fn string(&mut self) -> R<String> {
        match self.peek().clone() {
            Tok::Str(s) => {
                self.next();
                Ok(s)
            }
            _ => self.err("문자열"),
        }
    }
    fn semis(&mut self) {
        while self.eat_sym(";") {}
    }
    fn ident_list(&mut self) -> R<Vec<(String, Span)>> {
        let mut v = vec![];
        loop {
            let sp = self.span();
            v.push((self.ident()?, sp));
            if !self.eat_sym(",") {
                return Ok(v);
            }
        }
    }

    fn spec(&mut self) -> R<Spec> {
        let mut spec = Spec::default();
        loop {
            self.semis();
            let sp = self.span();
            match self.peek().clone() {
                Tok::Eof => return Ok(spec),
                Tok::Ident(kw) => {
                    self.next();
                    match kw.as_str() {
                        "enum" => {
                            let name = self.ident()?;
                            self.expect_sym("{")?;
                            let variants = self.ident_list()?.into_iter().map(|v| v.0).collect();
                            self.expect_sym("}")?;
                            spec.enums.push(EnumDecl { name, variants, span: sp });
                        }
                        "actor" => {
                            let name = self.ident()?;
                            // 마지막 선언이 조용히 이기면 첫 actor를 쓴 정책들이 연쇄 오류가 된다. 원인인 중복을 먼저 알린다.
                            if let Some((first, _)) = &spec.actor {
                                return Err(Diag::new(
                                    "DEF.MULTIPLE_ACTORS",
                                    format!(
                                        "actor는 정확히 하나만 선언함: `{first}`가 이미 actor인데 `actor {name}`이 또 있음. 호출자 행을 가리키는 resource 하나만 남긴다"
                                    ),
                                    sp,
                                ));
                            }
                            spec.actor = Some((name, sp));
                        }
                        "predicate" => {
                            let name = self.ident()?;
                            let params = self.params_paren()?;
                            self.expect_sym("=")?;
                            let body = self.expr()?;
                            spec.predicates.push(Predicate { name, params, body, span: sp });
                        }
                        "access" => {
                            let name = self.ident()?;
                            let params = if self.is_sym("(") { self.params_paren()? } else { vec![] };
                            self.expect_sym("=")?;
                            let body = if self.is_kw("totalOfVisible") {
                                self.next();
                                self.expect_sym("(")?;
                                let bsp = self.span();
                                let r = self.ident()?;
                                self.expect_sym(")")?;
                                AccessBody::TotalOfVisible(r, bsp)
                            } else {
                                AccessBody::Guard(self.expr()?)
                            };
                            spec.accesses.push(Access { name, params, body, span: sp });
                        }
                        "limit" => {
                            let name = self.ident()?;
                            self.expect_kw("on")?;
                            let on = self.ident()?;
                            self.expect_sym("=")?;
                            self.expect_kw("atMost")?;
                            let at_most = self.int()?;
                            self.expect_kw("where")?;
                            let cond = self.expr()?;
                            spec.limits.push(Limit { name, on, at_most, cond, span: sp });
                        }
                        "budget" => {
                            let name = self.ident()?;
                            let budget = self.budget_body(sp)?;
                            spec.budgets.push(BudgetPreset { name, budget, span: sp });
                        }
                        "error" => {
                            let name = self.ident()?;
                            let message = self.string()?;
                            spec.errors.push(ErrorDecl { name, message, span: sp });
                        }
                        "resource" => spec.resources.push(self.resource(sp)?),
                        "operation" => spec.operations.push(self.extension_with_policy(sp, true)?),
                        other => return Err(Diag::new("DEF.PARSE_UNKNOWN_DECL", format!("알 수 없는 선언 `{other}`"), sp)),
                    }
                }
                _ => return self.err("선언"),
            }
        }
    }

    fn params_paren(&mut self) -> R<Params> {
        self.expect_sym("(")?;
        let mut v = vec![];
        if !self.is_sym(")") {
            loop {
                let n = self.ident()?;
                self.expect_sym(":")?;
                v.push((n, self.type_ref()?));
                if !self.eat_sym(",") {
                    break;
                }
            }
        }
        self.expect_sym(")")?;
        Ok(v)
    }

    fn params_block(&mut self) -> R<Params> {
        self.expect_sym("{")?;
        let mut v = vec![];
        loop {
            self.semis();
            if self.eat_sym("}") {
                return Ok(v);
            }
            let n = self.ident()?;
            self.expect_sym(":")?;
            v.push((n, self.type_ref()?));
        }
    }

    // The opening parenthesis has already been consumed. This bounded grammar
    // deliberately cannot recurse into general TypeRef modifiers or SQL types.
    fn record_type_body(&mut self, depth: u8) -> R<String> {
        let sp = self.span();
        if depth > 2 {
            return Err(Diag::new("DEF.TYPE_MISMATCH", "Record nesting is limited to two levels", sp));
        }
        let mut fields = Vec::new();
        let mut seen = BTreeSet::new();
        loop {
            let name = self.ident()?;
            if !crate::sema::record_key(&name) || !seen.insert(name.clone()) || fields.len() == 8 {
                return Err(Diag::new("DEF.TYPE_MISMATCH", "Record requires 1..8 distinct safe ASCII field names", sp));
            }
            let optional = self.eat_sym("?");
            self.expect_sym(":")?;
            let mut ty = self.ident()?;
            match ty.as_str() {
                "Text" | "Int" | "Bool" => {}
                "List" => {
                    self.expect_sym("(")?;
                    let element = self.ident()?;
                    self.expect_sym(",")?;
                    let max = self.int()?;
                    self.expect_sym(")")?;
                    if !matches!(element.as_str(), "Text" | "Int" | "Bool") || !(1..=8).contains(&max) {
                        return Err(Diag::new("DEF.TYPE_MISMATCH", "Record List requires primitive elements and 1..8 items", sp));
                    }
                    ty = format!("List<{element},{max}>");
                }
                "Record" => {
                    self.expect_sym("(")?;
                    ty = self.record_type_body(depth + 1)?;
                }
                _ => return Err(Diag::new("DEF.TYPE_MISMATCH", "Unsupported Record field type", sp)),
            }
            if self.eat_sym("?") {
                ty.push('?');
            }
            fields.push((name, optional, ty));
            if self.eat_sym(")") {
                break;
            }
            self.expect_sym(",")?;
        }
        fields.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(format!("Record<{}>", serde_json::to_string(&fields).expect("record descriptor serialization")))
    }

    /// After `default`: a literal, `now` or `actor`. Which of them fits the field is `default_values.rs`'s decision.
    fn field_default(&mut self) -> R<FieldDefault> {
        let span = self.span();
        let value = match self.peek().clone() {
            Tok::Int(n) => {
                self.next();
                DefaultValue::Int(n)
            }
            Tok::Sym("-") => {
                self.next();
                DefaultValue::Int(-self.int()?)
            }
            Tok::Str(s) => {
                self.next();
                DefaultValue::Text(s)
            }
            Tok::Ident(word) => {
                self.next();
                match word.as_str() {
                    "true" | "false" => DefaultValue::Bool(word == "true"),
                    "now" => DefaultValue::Now,
                    "actor" => DefaultValue::Actor,
                    _ => DefaultValue::Variant(word),
                }
            }
            _ => return self.err("`database` 또는 기본값(리터럴, `now`, `actor`)"),
        };
        Ok(FieldDefault { value, span })
    }

    pub fn type_ref(&mut self) -> R<TypeRef> {
        let span = self.span();
        let name = self.ident()?;
        let mut t = TypeRef {
            database_default: false,
            default: None,
            encrypted: None,
            name,
            id_of: false,
            nullable: false,
            range: None,
            decimal: None,
            span,
        };
        if self.eat_sym(".") {
            self.expect_kw("Id")?;
            t.id_of = true;
        }
        if self.eat_sym("(") {
            if t.name == "Record" && !t.id_of {
                t.name = self.record_type_body(1)?;
            } else if t.name == "List" && !t.id_of {
                let element = self.ident()?;
                self.expect_sym(",")?;
                let max = self.int()?;
                self.expect_sym(")")?;
                if !matches!(element.as_str(), "Text" | "Int" | "Bool") || !(1..=64).contains(&max) {
                    return Err(Diag::new("DEF.TYPE_MISMATCH", "List(element,max) requires Text, Int or Bool and 1..64 items", span));
                }
                t.name = format!("List<{element},{max}>");
            } else if t.name == "Decimal" {
                let precision = self.int()?;
                self.expect_sym(",")?;
                let scale = self.int()?;
                self.expect_sym(")")?;
                if !(1..=38).contains(&precision) || scale < 0 || scale > precision {
                    return Err(Diag::new("DEF.BAD_DECIMAL_TYPE", "Decimal은 1 <= precision <= 38, 0 <= scale <= precision이어야 함", span));
                }
                t.decimal = Some((precision as u8, scale as u8));
            } else {
                let lo = self.range_bound(t.name == "Int")?;
                self.expect_sym("..")?;
                let hi = self.range_bound(t.name == "Int")?;
                self.expect_sym(")")?;
                t.range = Some((lo, hi));
            }
        }
        if self.eat_sym("?") {
            t.nullable = true;
        }
        loop {
            if self.is_kw("default") && !t.database_default && t.default.is_none() {
                self.next();
                if self.is_kw("database") {
                    self.next();
                    t.database_default = true;
                } else {
                    t.default = Some(self.field_default()?);
                }
            } else if self.is_kw("default") && !self.toks.get(self.pos + 1).is_some_and(|next| next.tok == Tok::Sym(":")) {
                return Err(Diag::new(
                    "DEF.DEFAULT_NOT_ALLOWED",
                    "한 필드에는 default를 하나만 쓴다(`default database`와 값 default는 함께 쓸 수 없음)",
                    self.span(),
                ));
            } else if self.is_kw("encrypted") && !self.toks.get(self.pos + 1).is_some_and(|next| next.tok == Tok::Sym(":")) {
                let span = self.span();
                self.next();
                if t.encrypted.is_some() {
                    return Err(Diag::new("DEF.ENCRYPTED_REDUNDANT_OPTION", "encrypted modifier 중복", span));
                }
                if !self.eat_sym("(") {
                    return Err(Diag::new("DEF.ENCRYPTED_MISSING_SCOPE", "encrypted(scope: service|참조필드) 필요", span));
                }
                let mut seen = BTreeSet::new();
                let mut scope = None;
                let mut lookup_eq = false;
                if !self.eat_sym(")") {
                    loop {
                        let option = self.ident()?;
                        if !seen.insert(option.clone()) {
                            return Err(Diag::new("DEF.ENCRYPTED_REDUNDANT_OPTION", "암호화 옵션 중복", span));
                        }
                        self.expect_sym(":")?;
                        let value = self.ident()?;
                        match option.as_str() {
                            "scope" => scope = Some(value),
                            "lookup" if value == "eq" => lookup_eq = true,
                            _ => return Err(Diag::new("DEF.ENCRYPTED_BAD_OPTION", "암호화 옵션은 scope와 lookup: eq뿐임", span)),
                        }
                        if self.eat_sym(")") {
                            break;
                        }
                        self.expect_sym(",")?;
                    }
                }
                let scope = scope.ok_or_else(|| Diag::new("DEF.ENCRYPTED_MISSING_SCOPE", "암호화 scope를 명시한다", span))?;
                t.encrypted = Some(Encryption { scope, lookup_eq, span });
            } else {
                break;
            }
        }
        Ok(t)
    }

    fn resource(&mut self, span: Span) -> R<Resource> {
        let mut r = Resource { name: self.ident()?, span, ..Default::default() };
        let mut seen = BTreeSet::new();
        self.expect_sym("{")?;
        loop {
            self.semis();
            if self.eat_sym("}") {
                return Ok(r);
            }
            let sp = self.span();
            let kw = self.ident()?;
            if matches!(kw.as_str(), "fields" | "docs") {
                once(&mut seen, &kw, sp, "resource")?;
            }
            match kw.as_str() {
                "fields" => {
                    self.expect_sym("{")?;
                    loop {
                        self.semis();
                        if self.eat_sym("}") {
                            break;
                        }
                        let fsp = self.span();
                        let name = self.ident()?;
                        self.expect_sym(":")?;
                        let ty = self.type_ref()?;
                        let on_delete = if self.is_kw("on") {
                            self.expect_kw("on")?;
                            self.expect_kw("delete")?;
                            let action = if self.is_kw("cascade") {
                                self.expect_kw("cascade")?;
                                RefAction::Cascade
                            } else if self.is_kw("restrict") {
                                self.expect_kw("restrict")?;
                                RefAction::Restrict
                            } else if self.is_kw("set") {
                                self.expect_kw("set")?;
                                self.expect_kw("null")?;
                                RefAction::SetNull
                            } else {
                                return self.err("cascade, restrict 또는 set null");
                            };
                            Some(action)
                        } else {
                            None
                        };
                        r.fields.push(Field { name, ty, on_delete, span: fsp });
                    }
                }
                "rows" => {
                    self.expect_kw("read")?;
                    self.expect_kw("when")?;
                    if r.row_read.is_some() {
                        return Err(Diag::new("DEF.DUPLICATE", "rows read 정책 중복", sp));
                    }
                    r.row_read = Some(self.expr()?);
                }
                "field" => {
                    let f = self.ident()?;
                    self.expect_kw("read")?;
                    self.expect_kw("when")?;
                    r.field_read.push((f, self.expr()?, sp));
                }
                "expose" => {
                    if self.is_kw("apply") {
                        self.next();
                        let names = self.ident_list()?;
                        let transition = names[0].0.clone();
                        let mut ea =
                            ExposeApply { transition, targets: vec![], bulk: None, target_access: None, same_scope: None, internal: false, span: sp };
                        let mut aseen = BTreeSet::new();
                        self.expect_sym("{")?;
                        loop {
                            self.semis();
                            if self.eat_sym("}") {
                                break;
                            }
                            let ksp = self.span();
                            let key = self.ident()?;
                            once(&mut aseen, &key, ksp, "expose apply")?;
                            match key.as_str() {
                                "target" => ea.targets = self.ident_list()?,
                                "bulk" => {
                                    self.expect_kw("maxRows")?;
                                    ea.bulk = Some(self.int()?);
                                }
                                "targetAccess" => ea.target_access = Some(self.ident()?),
                                "sameScope" => ea.same_scope = Some(self.unary()?),
                                "internal" => ea.internal = true,
                                o => return Err(Diag::new("DEF.PARSE_UNKNOWN_KEY", format!("expose apply 안 알 수 없는 키 `{o}`"), ksp)),
                            }
                        }
                        if names.len() > 1 {
                            r.expose_apply_groups.push(ExposeApplyGroup { transitions: names, template: ea });
                        } else {
                            r.expose_apply.push(ea);
                        }
                    } else if self.is_kw("create") {
                        self.next();
                        if r.expose_create.is_some() {
                            return Err(Diag::new("DEF.DUPLICATE", "expose create 중복", sp));
                        }
                        let mut ec = ExposeCreate { allow: None, fields: vec![], span: sp };
                        let mut cseen = BTreeSet::new();
                        self.expect_sym("{")?;
                        loop {
                            self.semis();
                            if self.eat_sym("}") {
                                break;
                            }
                            let ksp = self.span();
                            let key = self.ident()?;
                            once(&mut cseen, &key, ksp, "expose create")?;
                            match key.as_str() {
                                "allow" => ec.allow = Some(self.expr()?),
                                "fields" => ec.fields = self.ident_list()?,
                                o => return Err(Diag::new("DEF.PARSE_UNKNOWN_KEY", format!("expose create 안 알 수 없는 키 `{o}`"), ksp)),
                            }
                        }
                        r.expose_create = Some(ec);
                    } else if self.is_kw("compose") {
                        self.next();
                        if r.expose_compose.is_some() {
                            return Err(Diag::new("DEF.DUPLICATE", "expose compose 중복", sp));
                        }
                        let mut ec = ExposeCompose { bulk: None, same_scope: None, transitions: vec![], creates: vec![], self_row: None, span: sp };
                        let mut cseen = BTreeSet::new();
                        self.expect_sym("{")?;
                        loop {
                            self.semis();
                            if self.eat_sym("}") {
                                break;
                            }
                            let ksp = self.span();
                            let key = self.ident()?;
                            if key != "create" {
                                once(&mut cseen, &key, ksp, "expose compose")?;
                            }
                            match key.as_str() {
                                "bulk" => {
                                    self.expect_kw("maxRows")?;
                                    ec.bulk = Some(self.int()?);
                                }
                                "sameScope" => ec.same_scope = Some(self.unary()?),
                                "transitions" => ec.transitions = self.ident_list()?,
                                "selfRow" => {
                                    let a = self.ident()?;
                                    self.expect_kw("by")?;
                                    ec.self_row = Some((a, self.ident()?, ksp));
                                }
                                "create" => {
                                    let res = self.ident()?;
                                    self.expect_kw("from")?;
                                    let mut srcs = vec![self.unary()?];
                                    while self.eat_sym(",") {
                                        srcs.push(self.unary()?);
                                    }
                                    ec.creates.push((res, srcs, ksp));
                                }
                                o => return Err(Diag::new("DEF.PARSE_UNKNOWN_KEY", format!("expose compose 안 알 수 없는 키 `{o}`"), ksp)),
                            }
                        }
                        r.expose_compose = Some(ec);
                    } else if self.is_kw("upsert") {
                        self.next();
                        if r.expose_upsert.is_some() {
                            return Err(Diag::new("DEF.DUPLICATE", "expose upsert 중복", sp));
                        }
                        let mut eu = ExposeUpsert { key: vec![], on_conflict: None, span: sp };
                        let mut useen = BTreeSet::new();
                        self.expect_sym("{")?;
                        loop {
                            self.semis();
                            if self.eat_sym("}") {
                                break;
                            }
                            let ksp = self.span();
                            let key = self.ident()?;
                            once(&mut useen, &key, ksp, "expose upsert")?;
                            match key.as_str() {
                                "key" => eu.key = self.ident_list()?,
                                "onConflict" => {
                                    let name_span = self.span();
                                    eu.on_conflict = Some((self.ident()?, name_span));
                                }
                                o => return Err(Diag::new("DEF.PARSE_UNKNOWN_KEY", format!("expose upsert 안 알 수 없는 키 `{o}`"), ksp)),
                            }
                        }
                        r.expose_upsert = Some(eu);
                    } else if self.is_kw("aggregate") {
                        self.next();
                        let asp = self.span();
                        r.expose_aggregates.push((self.ident()?, asp));
                    } else {
                        self.expect_kw("read")?;
                        if r.expose_read.is_some() {
                            return Err(Diag::new("DEF.DUPLICATE", "expose read 중복", sp));
                        }
                        r.expose_read = Some(self.expose_read(sp)?);
                    }
                }
                "aggregate" => r.aggregates.push(self.aggregate(sp)?),
                "transition" => {
                    let name = self.ident()?;
                    self.expect_sym("{")?;
                    let (mut from, mut to, mut allow, mut repeat) = (None, vec![], None, None);
                    let (mut patch, mut expect) = (vec![], vec![]);
                    let mut input = vec![];
                    let mut delete = false;
                    let mut effects = vec![];
                    let mut requires = vec![];
                    let mut tseen = BTreeSet::new();
                    loop {
                        self.semis();
                        if self.eat_sym("}") {
                            break;
                        }
                        let ksp = self.span();
                        let key = self.ident()?;
                        let is_delete_effect = key == "delete"
                            && (self.is_kw("many")
                                || (matches!(self.peek(), Tok::Ident(s) if s.chars().next().is_some_and(|c| c.is_uppercase()))
                                    && self.pos + 1 < self.toks.len()
                                    && matches!(&self.toks[self.pos + 1].tok, Tok::Ident(w) if w == "where" || w == "when")));
                        if key != "create" && key != "notify" && key != "update" && key != "require" && !is_delete_effect {
                            once(&mut tseen, &key, ksp, "transition")?;
                        }
                        match key.as_str() {
                            "from" => from = Some(self.expr()?),
                            "require" => requires.push(self.require(ksp)?),
                            "to" => to = self.assignments()?,
                            "delete" if !is_delete_effect => delete = true,
                            "delete" => {
                                let many = self.is_kw("many");
                                if many {
                                    self.next();
                                }
                                let resource = self.ident()?;
                                let max_rows = if many {
                                    self.expect_kw("maxRows")?;
                                    Some(self.int()?)
                                } else {
                                    None
                                };
                                let when = self.effect_when()?;
                                self.expect_kw("where")?;
                                let mut matches = vec![];
                                loop {
                                    let f = self.ident()?;
                                    self.expect_sym("=")?;
                                    matches.push((f, self.unary()?));
                                    if !self.is_kw("and") {
                                        break;
                                    }
                                    self.next();
                                }
                                effects.push(Effect::Delete { resource, max_rows, when, matches, span: ksp });
                            }
                            "input" => input = self.params_block()?,
                            "patch" => patch = self.ident_list()?,
                            "expect" => expect = self.ident_list()?,
                            "allow" => allow = Some(self.expr()?),
                            "repeat" => repeat = Some((self.ident()?, ksp)),
                            "create" => {
                                let resource = self.ident()?;
                                let when = self.effect_when()?;
                                self.expect_sym("{")?;
                                let mut values = vec![];
                                loop {
                                    self.semis();
                                    if self.eat_sym("}") {
                                        break;
                                    }
                                    let f = self.ident()?;
                                    self.expect_sym("=")?;
                                    values.push((f, self.unary()?));
                                }
                                effects.push(Effect::Create { resource, when, values, span: ksp });
                            }
                            "update" => {
                                let many = self.is_kw("many");
                                if many {
                                    self.next();
                                }
                                let resource = self.ident()?;
                                let max_rows = if many {
                                    self.expect_kw("maxRows")?;
                                    Some(self.int()?)
                                } else {
                                    None
                                };
                                let when = self.effect_when()?;
                                self.expect_kw("where")?;
                                let mut matches = vec![];
                                loop {
                                    let f = self.ident()?;
                                    self.expect_sym("=")?;
                                    matches.push((f, self.unary()?));
                                    if !self.is_kw("and") {
                                        break;
                                    }
                                    self.next();
                                }
                                self.expect_sym("{")?;
                                let mut values = vec![];
                                loop {
                                    self.semis();
                                    if self.eat_sym("}") {
                                        break;
                                    }
                                    let f = self.ident()?;
                                    self.expect_sym("=")?;
                                    values.push((f, self.additive()?));
                                }
                                effects.push(Effect::Update { resource, max_rows, when, matches, values, span: ksp });
                            }
                            "notify" => {
                                let to = self.unary()?;
                                let topic = self.string()?;
                                let when = self.effect_when()?;
                                effects.push(Effect::Notify { to, topic, when, span: ksp });
                            }
                            // `to a = 1; b = 2`처럼 세미콜론으로 이은 대입은 항목 이름 자리에 필드가 와서 알 수 없는 항목으로 보인다. 원인인 구분자를 알려 준다.
                            o if !to.is_empty() && self.is_sym("=") => {
                                return Err(Diag::new(
                                    "DEF.PARSE_UNKNOWN_KEY",
                                    format!(
                                        "transition 안 알 수 없는 항목 `{o}`. `to` 절의 대입은 세미콜론이 아니라 쉼표로 구분함(예: `to done = true, {o} = {o} + 1`). 세미콜론은 `from`·`to`·`allow` 같은 항목 사이에만 씀"
                                    ),
                                    ksp,
                                ));
                            }
                            o => return Err(Diag::new("DEF.PARSE_UNKNOWN_KEY", format!("transition 안 알 수 없는 항목 `{o}`"), sp)),
                        }
                    }
                    let (from, allow) = required_transition_parts(&name, from, allow, delete || !to.is_empty() || !patch.is_empty(), sp)?;
                    r.transitions.push(Transition { name, input, patch, expect, from, to, delete, allow, repeat, effects, requires, span: sp });
                }
                "unique" => r.uniques.push((self.ident_list()?, sp)),
                "check" => {
                    let n = self.ident()?;
                    self.expect_kw("when")?;
                    r.checks.push((n, self.expr()?, sp));
                }
                "invariant" => {
                    let n = self.ident()?;
                    self.expect_kw("per")?;
                    r.invariants.push((n.clone(), self.ident()?, sp));
                    if self.is_kw("deferred") {
                        self.next();
                        r.deferred_invariants.push(n);
                    }
                }
                "extension" => r.extensions.push(self.extension(sp)?),
                "docs" => {
                    self.expect_sym("{")?;
                    let mut d = Docs { summary: None, visibility: None, span: sp };
                    let mut dseen = BTreeSet::new();
                    loop {
                        self.semis();
                        if self.eat_sym("}") {
                            break;
                        }
                        let ksp = self.span();
                        let key = self.ident()?;
                        once(&mut dseen, &key, ksp, "docs")?;
                        match key.as_str() {
                            "summary" => d.summary = Some(self.string()?),
                            "visibility" => d.visibility = Some(self.ident()?),
                            o => return Err(Diag::new("DEF.PARSE_UNKNOWN_KEY", format!("docs 안 알 수 없는 키 `{o}`"), sp)),
                        }
                    }
                    r.docs = Some(d);
                }
                o => return Err(Diag::new("DEF.PARSE_UNKNOWN_KEY", format!("resource 안 알 수 없는 항목 `{o}`"), sp)),
            }
        }
    }

    fn expose_read(&mut self, span: Span) -> R<ExposeRead> {
        let mut e = ExposeRead { span, ..Default::default() };
        let mut eseen = BTreeSet::new();
        self.expect_sym("{")?;
        loop {
            self.semis();
            if self.eat_sym("}") {
                return Ok(e);
            }
            let sp = self.span();
            let key = self.ident()?;
            if key != "traverse" && key != "window" {
                once(&mut eseen, &key, sp, "expose read")?;
            }
            match key.as_str() {
                "select" => e.select.extend(self.ident_list()?),
                "filter" => loop {
                    let fsp = self.span();
                    let f = self.ident()?;
                    self.expect_sym(".")?;
                    e.filter.push((f, self.ident()?, fsp));
                    if !self.eat_sym(",") {
                        break;
                    }
                },
                "sort" => e.sort.extend(self.ident_list()?),
                "refIds" => e.ref_ids.extend(self.ident_list()?),
                "report" => loop {
                    let fsp = self.span();
                    let field = self.ident()?;
                    self.expect_sym(".")?;
                    let bucket = self.ident()?;
                    e.report.push((format!("{field}.{bucket}"), fsp));
                    if !self.eat_sym(",") {
                        break;
                    }
                },
                "reportSum" => e.report_sum = Some((self.ident()?, sp)),
                "reportFilter" => loop {
                    let fsp = self.span();
                    let field = self.ident()?;
                    self.expect_sym(".")?;
                    let op = self.ident()?;
                    e.report_filter.push((format!("{field}.{op}"), fsp));
                    if !self.eat_sym(",") {
                        break;
                    }
                },
                "window" => {
                    let name = self.ident()?;
                    self.expect_sym("=")?;
                    e.windows.push(self.window_body(name, sp)?);
                }
                "relationFilter" | "relationSort" => loop {
                    let fsp = self.span();
                    let rel = self.ident()?;
                    self.expect_sym(".")?;
                    let field = self.ident()?;
                    let path = format!("{rel}.{field}");
                    if key == "relationFilter" {
                        self.expect_sym(".")?;
                        e.relation_filter.push((format!("{path}.{}", self.ident()?), fsp));
                    } else {
                        e.relation_sort.push((path, fsp));
                    }
                    if !self.eat_sym(",") {
                        break;
                    }
                },
                "traverse" => {
                    let rel = self.ident()?;
                    if self.is_kw("via") {
                        self.next();
                        let m = self.traverse_many(rel, sp)?;
                        e.traverse_many.push(m);
                        continue;
                    }
                    self.expect_sym("{")?;
                    self.semis();
                    self.expect_kw("select")?;
                    let sel = self.ident_list()?;
                    self.semis();
                    self.expect_sym("}")?;
                    e.traverse.push((rel, sel, sp));
                }
                "budget" => {
                    // `budget Name [{ overrides }]` names a top-level preset; `budget { .. }` is the inline form.
                    if let Tok::Ident(name) = self.peek().clone() {
                        self.next();
                        let overrides = if self.is_sym("{") { self.budget_body(sp)? } else { Budget { span: sp, ..Default::default() } };
                        e.budget_ref = Some(BudgetRef { name, overrides, span: sp });
                    } else {
                        e.budget = Some(self.budget_body(sp)?);
                    }
                }
                o => return Err(Diag::new("DEF.PARSE_UNKNOWN_KEY", format!("expose read 안 알 수 없는 항목 `{o}`"), sp)),
            }
        }
    }

    /// `{ rows N; depth N; deadline 2s; cost N; .. }`: the block of an inline `budget`, of a top-level preset and of a preset override.
    fn budget_body(&mut self, sp: Span) -> R<Budget> {
        let mut b = Budget { span: sp, ..Default::default() };
        let mut bseen = BTreeSet::new();
        self.expect_sym("{")?;
        loop {
            self.semis();
            if self.eat_sym("}") {
                break;
            }
            let ksp = self.span();
            let key = self.ident()?;
            once(&mut bseen, &key, ksp, "budget")?;
            match key.as_str() {
                "rows" => b.rows = Some(self.int()?),
                "depth" => b.depth = Some(self.int()?),
                "deadline" => b.deadline_ms = Some(self.dur()?),
                "cost" => b.cost = Some(self.int()?),
                "offset" => b.offset = Some(self.int()?),
                // 값 없는 선언 키. 있으면 켠다.
                "cursor" => b.cursor = true,
                "nullableCursor" => b.nullable_cursor = true,
                "booleanFilter" => b.boolean_filter = true,
                "windowRows" => b.window_rows = Some(self.int()?),
                o => return Err(Diag::new("DEF.PARSE_UNKNOWN_KEY", format!("budget 안 알 수 없는 키 `{o}`"), sp)),
            }
        }
        Ok(b)
    }

    /// `fn [field] [partition a, b] order c [asc|desc], .. [rows N preceding | rows unbounded preceding]` (`=` 이후부터).
    /// 문자열 형식(`.h.ts`/`.h.py`)도 같은 함수로 읽어 모든 작성 형식의 사실이 같다.
    fn window_body(&mut self, name: String, span: Span) -> R<WindowDecl> {
        let fsp = self.span();
        let func = self.ident()?;
        if !matches!(func.as_str(), "rowNumber" | "rank" | "denseRank" | "sum" | "avg") {
            return Err(Diag::new("DEF.UNSUPPORTED", format!("window 함수 `{func}` 없음. rowNumber, rank, denseRank, sum, avg"), fsp));
        }
        let takes_field = matches!(func.as_str(), "sum" | "avg");
        let field = if takes_field {
            let fsp = self.span();
            Some((self.ident()?, fsp))
        } else {
            None
        };
        let mut w = WindowDecl { name, func, field, partition: vec![], order: vec![], frame: None, span };
        if self.is_kw("partition") {
            self.next();
            w.partition = self.ident_list()?;
        }
        if self.is_kw("order") {
            self.next();
            loop {
                let osp = self.span();
                let f = self.ident()?;
                let desc = if self.is_kw("desc") {
                    self.next();
                    true
                } else {
                    if self.is_kw("asc") {
                        self.next();
                    }
                    false
                };
                w.order.push((f, desc, osp));
                if !self.eat_sym(",") {
                    break;
                }
            }
        }
        if self.is_kw("rows") {
            self.next();
            w.frame = Some(if self.is_kw("unbounded") {
                self.next();
                None
            } else {
                Some(self.int()?)
            });
            self.expect_kw("preceding")?;
        }
        Ok(w)
    }

    /// `traverse <name> via <Child>.<field> { select ..; sort <f> [asc|desc]; limit <n> }` (via 이후부터).
    fn traverse_many(&mut self, name: String, span: Span) -> R<TraverseMany> {
        let child = self.ident()?;
        if !self.is_sym(".") {
            return Err(Diag::new(
                "DEF.TRAVERSE_VIA_FORM",
                format!(
                    "`traverse {name} via {child}`: via 뒤에는 자식 resource와 그 안의 참조 필드를 `Child.field`로 씀(예: `traverse {name} via Child.{child} {{ select a; limit 10 }}`). `via field`만 쓸 수 없음"
                ),
                self.span(),
            ));
        }
        self.expect_sym(".")?;
        let via = self.ident()?;
        let mut m = TraverseMany { name, child, via, select: vec![], sort: None, limit: None, span };
        let mut seen = BTreeSet::new();
        self.expect_sym("{")?;
        loop {
            self.semis();
            if self.eat_sym("}") {
                return Ok(m);
            }
            let sp = self.span();
            let key = self.ident()?;
            once(&mut seen, &key, sp, "traverse")?;
            match key.as_str() {
                "select" => m.select = self.ident_list()?,
                "sort" => {
                    let fsp = self.span();
                    let f = self.ident()?;
                    let desc = if self.is_kw("desc") {
                        self.next();
                        true
                    } else {
                        if self.is_kw("asc") {
                            self.next();
                        }
                        false
                    };
                    m.sort = Some((f, desc, fsp));
                }
                "limit" => m.limit = Some(self.int()?),
                o => return Err(Diag::new("DEF.PARSE_UNKNOWN_KEY", format!("traverse 안 알 수 없는 항목 `{o}`"), sp)),
            }
        }
    }

    fn aggregate(&mut self, span: Span) -> R<Aggregate> {
        let name = self.ident()?;
        self.expect_sym(":")?;
        let ty = self.type_ref()?;
        let mut a = Aggregate {
            name,
            ty,
            input: vec![],
            source: None,
            source_access: None,
            group_key: None,
            where_: None,
            caller_filter: None,
            row_output: None,
            release: None,
            span,
        };
        let mut aseen = BTreeSet::new();
        self.expect_sym("{")?;
        loop {
            self.semis();
            if self.eat_sym("}") {
                return Ok(a);
            }
            let sp = self.span();
            let key = self.ident()?;
            once(&mut aseen, &key, sp, "aggregate")?;
            match key.as_str() {
                "input" => a.input = self.params_block()?,
                "source" => a.source = Some(self.ident()?),
                "sourceAccess" => {
                    let n = self.ident()?;
                    a.source_access = Some(if self.is_sym("(") { AccessRef::Call(n, self.call_args()?) } else { AccessRef::Name(n) });
                }
                "groupKey" => a.group_key = Some(self.ident()?),
                "where" => a.where_ = Some(self.expr()?),
                "callerFilter" => a.caller_filter = Some(self.ident()?),
                "rowOutput" => a.row_output = Some(self.ident()?),
                "release" => {
                    // 호스트 형식과 동일한 문자열로 남긴다. sumProduct만 두 필드를 받는다.
                    let f = self.ident()?;
                    // `release count public`: 숨은 행도 세는 공개 count의 명시 선택(기본 count는 원본 `rows read`를 적용한다).
                    if f == "count" && self.is_kw("public") {
                        self.next();
                        a.release = Some("count public".to_string());
                        continue;
                    }
                    a.release = Some(if self.is_sym("(") { self.aggregate_release_call(f)? } else { f });
                }
                o => return Err(Diag::new("DEF.PARSE_UNKNOWN_KEY", format!("aggregate 안 알 수 없는 키 `{o}`"), sp)),
            }
        }
    }

    fn aggregate_release_call(&mut self, name: String) -> R<String> {
        self.expect_sym("(")?;
        let field = self.ident()?;
        let fields = if name == "sumProduct" {
            self.expect_sym(",")?;
            format!("{field},{}", self.ident()?)
        } else {
            field
        };
        self.expect_sym(")")?;
        Ok(format!("{name}({fields})"))
    }

    /// BIZ-01: the optional `when condition` guard of a transition effect (any kind).
    fn effect_when(&mut self) -> R<Option<Expr>> {
        if !self.is_kw("when") {
            return Ok(None);
        }
        self.next();
        Ok(Some(self.expr()?))
    }

    /// `cond else NAME` after the `require` keyword.
    fn require(&mut self, span: Span) -> R<Require> {
        let cond = self.expr()?;
        self.expect_kw("else")?;
        let error_span = self.span();
        let error = self.ident()?;
        Ok(Require { cond, error, error_span, span })
    }

    fn extension(&mut self, span: Span) -> R<Extension> {
        self.extension_with_policy(span, false)
    }

    fn extension_with_policy(&mut self, span: Span, operation: bool) -> R<Extension> {
        let kind = self.ident()?;
        let name = self.ident()?;
        let mut x = Extension {
            kind,
            name,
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
            requires: vec![],
            span,
        };
        let mut xseen = BTreeSet::new();
        self.expect_sym("{")?;
        loop {
            self.semis();
            if self.eat_sym("}") {
                return Ok(x);
            }
            let sp = self.span();
            let key = self.ident()?;
            let block = if operation { "operation" } else { "extension" };
            if key != "require" || !operation {
                once(&mut xseen, &key, sp, block)?;
            }
            match key.as_str() {
                "allow" if operation => x.allow = Some(self.expr()?),
                "require" if operation => x.requires.push(self.require(sp)?),
                "native" => {
                    if !operation {
                        return Err(Diag::new("DEF.PARSE_UNKNOWN_KEY", format!("{block} 안 알 수 없는 키 `native`"), sp));
                    }
                    x.native_keyed = Some(self.native_keyed(sp)?);
                }
                "input" => x.input = self.params_block()?,
                "output" => x.output = self.params_block()?,
                "chunk" | "maxChunks" | "maxBytes" if !operation => {
                    return Err(Diag::new("DEF.PARSE_UNKNOWN_KEY", format!("{block} 안 알 수 없는 키 `{key}`"), sp));
                }
                "chunk" => x.chunk = self.params_block()?,
                "maxChunks" => x.max_chunks = Some(self.int()?.max(0) as u64),
                "maxBytes" => x.max_bytes = Some(self.int()?.max(0) as u64),
                "access" => loop {
                    let r = self.ident()?;
                    if r == "redis" && matches!(self.peek(), Tok::Str(_)) {
                        // `redis "facereview:blacklist:*"`: key names carry `:` and `*`, which no identifier can.
                        x.access.push((r, self.string()?));
                    } else {
                        self.expect_sym(".")?;
                        x.access.push((r, self.ident()?));
                    }
                    if !self.eat_sym(",") {
                        break;
                    }
                },
                "effect" => x.effect = self.ident()?,
                "deadline" => x.deadline_ms = Some(self.dur()?),
                "implementation" => x.implementation = self.string()?,
                "internal" => x.internal = true,
                "priority" | "queue" | "workflow" if !operation => {
                    return Err(Diag::new("DEF.PARSE_UNKNOWN_KEY", format!("{block} 안 알 수 없는 키 `{key}`"), sp));
                }
                "priority" => x.priority = Some((self.ident()?, sp)),
                "queue" => x.queue = Some((self.ident()?, sp)),
                "workflow" => x.workflow = Some(self.workflow(sp)?),
                o => return Err(Diag::new("DEF.PARSE_UNKNOWN_KEY", format!("{block} 안 알 수 없는 키 `{o}`"), sp)),
            }
        }
    }

    /// Lifetime or wait bound of a workflow: a duration token (`90m`, `30s`) or a whole number of `hours` / `days`.
    /// The ordinary duration lexer stops at minutes on purpose; days are only meaningful here.
    fn workflow_duration(&mut self) -> R<u64> {
        let sp = self.span();
        match self.peek().clone() {
            Tok::Dur(n) => {
                self.next();
                Ok(n)
            }
            Tok::Int(n) => {
                self.next();
                let unit = self.ident()?;
                let factor: u64 = match unit.as_str() {
                    "hour" | "hours" => 3_600_000,
                    "day" | "days" => 86_400_000,
                    _ => return Err(Diag::new("DEF.LEX_BAD_DURATION", format!("알 수 없는 시간 단위 `{unit}` (workflow: hours, days)"), sp)),
                };
                u64::try_from(n)
                    .ok()
                    .and_then(|n| n.checked_mul(factor))
                    .ok_or_else(|| Diag::new("DEF.LEX_DURATION_RANGE", "시간이 millisecond 지원 범위를 벗어남", sp))
            }
            _ => self.err("시간 값(예: 90m, 3 days)"),
        }
    }

    pub fn binding(&mut self) -> R<Binding> {
        let sp = self.span();
        match self.peek().clone() {
            Tok::Str(s) => {
                self.next();
                Ok(Binding::Text(s, sp))
            }
            Tok::Int(n) => {
                self.next();
                Ok(Binding::Int(n, sp))
            }
            Tok::Sym("-") => {
                self.next();
                Ok(Binding::Int(-self.int()?, sp))
            }
            Tok::Ident(w) if w == "true" || w == "false" => {
                self.next();
                Ok(Binding::Bool(w == "true", sp))
            }
            Tok::Ident(first) => {
                self.next();
                let mut path = vec![first];
                while self.eat_sym(".") {
                    path.push(self.ident()?);
                }
                Ok(Binding::Path(path, sp))
            }
            _ => self.err("값 출처(입력 경로, step 출력 또는 리터럴)"),
        }
    }

    fn binding_block(&mut self, what: &str) -> R<Vec<(String, Binding)>> {
        self.expect_sym("{")?;
        let mut v = vec![];
        let mut seen = BTreeSet::new();
        loop {
            self.semis();
            if self.eat_sym("}") {
                return Ok(v);
            }
            let sp = self.span();
            let name = self.ident()?;
            once(&mut seen, &name, sp, what)?;
            self.expect_sym(":")?;
            v.push((name, self.binding()?));
        }
    }

    fn workflow(&mut self, span: Span) -> R<Workflow> {
        let mut w = Workflow { expire_ms: None, failure: None, steps: vec![], result: vec![], span };
        let mut seen = BTreeSet::new();
        let mut names = BTreeSet::new();
        self.expect_sym("{")?;
        loop {
            self.semis();
            if self.eat_sym("}") {
                return Ok(w);
            }
            let sp = self.span();
            let key = self.ident()?;
            match key.as_str() {
                "expire" => {
                    once(&mut seen, &key, sp, "workflow")?;
                    w.expire_ms = Some(self.workflow_duration()?);
                }
                "failure" => {
                    once(&mut seen, &key, sp, "workflow")?;
                    let value_span = self.span();
                    w.failure = Some((self.ident()?, value_span));
                }
                "result" => {
                    once(&mut seen, &key, sp, "workflow")?;
                    w.result = self.binding_block("workflow result")?;
                }
                "step" => {
                    let name = self.ident()?;
                    once(&mut names, &name, sp, "workflow step")?;
                    w.steps.push(self.workflow_step(name, sp)?);
                }
                o => return Err(Diag::new("DEF.PARSE_UNKNOWN_KEY", format!("workflow 안 알 수 없는 키 `{o}`"), sp)),
            }
        }
    }

    fn workflow_step(&mut self, name: String, span: Span) -> R<WorkflowStep> {
        let mut step = WorkflowStep {
            name,
            after: vec![],
            operation: None,
            each: None,
            with: vec![],
            wait: None,
            payload: vec![],
            allow: None,
            when: None,
            compensate: None,
            span,
        };
        let mut seen = BTreeSet::new();
        self.expect_sym("{")?;
        loop {
            self.semis();
            if self.eat_sym("}") {
                return Ok(step);
            }
            let sp = self.span();
            let key = self.ident()?;
            once(&mut seen, &key, sp, "workflow step")?;
            match key.as_str() {
                "after" => step.after = self.ident_list()?,
                "operation" => {
                    let value_span = self.span();
                    step.operation = Some((self.ident()?, value_span));
                }
                "each" => {
                    let over = self.binding()?;
                    self.expect_kw("as")?;
                    let var = self.ident()?;
                    self.expect_kw("max")?;
                    step.each = Some(WorkflowEach { over, var, max: self.int()?, span: sp });
                }
                "with" => step.with = self.binding_block("workflow step with")?,
                "wait" => {
                    let signal = self.ident()?;
                    self.expect_kw("timeout")?;
                    step.wait = Some(WorkflowWait { signal, timeout_ms: self.workflow_duration()?, span: sp });
                }
                "payload" => step.payload = self.params_block()?,
                "allow" => step.allow = Some(self.expr()?),
                "when" => step.when = Some(self.expr()?),
                "compensate" => step.compensate = Some(self.workflow_compensate(sp)?),
                o => return Err(Diag::new("DEF.PARSE_UNKNOWN_KEY", format!("workflow step 안 알 수 없는 키 `{o}`"), sp)),
            }
        }
    }

    /// `compensate <operation> [with { ... }]`. Newlines are whitespace, so a `with` that follows `compensate <operation>` is always
    /// the compensation's own (the step's `with` is written before it; `compensate` is the last key of the step).
    fn workflow_compensate(&mut self, span: Span) -> R<WorkflowCompensate> {
        let operation_span = self.span();
        let operation = (self.ident()?, operation_span);
        let mut with = vec![];
        if self.is_kw("with") {
            self.next();
            with = self.binding_block("workflow step compensate with")?;
        }
        Ok(WorkflowCompensate { operation, with, span })
    }

    fn native_keyed(&mut self, span: Span) -> R<NativeKeyed> {
        self.expect_kw("keyed")?;
        let resource = self.ident()?;
        let mut plan = NativeKeyed { resource, key_input: String::new(), key_field: String::new(), projections: vec![], span };
        self.expect_sym("{")?;
        let mut seen = BTreeSet::new();
        loop {
            self.semis();
            if self.eat_sym("}") {
                break;
            }
            let at = self.span();
            let kind = self.ident()?;
            match kind.as_str() {
                "key" => {
                    once(&mut seen, "key", at, "native keyed")?;
                    plan.key_input = self.ident()?;
                    self.expect_sym("=")?;
                    plan.key_field = self.ident()?;
                }
                "path" => {
                    let output = self.ident()?;
                    self.expect_sym("=")?;
                    let mut path = vec![self.ident()?];
                    while self.eat_sym(".") {
                        path.push(self.ident()?);
                    }
                    let when = if self.is_kw("when") {
                        self.next();
                        Some(self.ident()?)
                    } else {
                        None
                    };
                    once(&mut seen, &output, at, "native keyed output")?;
                    plan.projections.push(NativeProjection::Path { output, path, when, span: at });
                }
                "predicate" => {
                    let output = self.ident()?;
                    self.expect_sym("=")?;
                    let predicate = self.ident()?;
                    once(&mut seen, &output, at, "native keyed output")?;
                    plan.projections.push(NativeProjection::Predicate { output, predicate, span: at });
                }
                other => return Err(Diag::new("DEF.PARSE_UNKNOWN_KEY", format!("native keyed 안 알 수 없는 항목 `{other}`"), at)),
            }
        }
        Ok(plan)
    }

    fn call_args(&mut self) -> R<Vec<Expr>> {
        self.expect_sym("(")?;
        let mut v = vec![];
        if !self.is_sym(")") {
            loop {
                v.push(self.expr()?);
                if !self.eat_sym(",") {
                    break;
                }
            }
        }
        self.expect_sym(")")?;
        Ok(v)
    }

    pub fn expr(&mut self) -> R<Expr> {
        let root = self.expression_depth == 0;
        if root {
            self.expression_nodes = 0;
        }
        let expr = self.nested_expression(Self::expression)?;
        if root && ast_depth(&expr) > MAX_AST_DEPTH {
            return Err(Diag::new("DEF.PARSE_NESTING", "정의식 AST 깊이 hard ceiling을 벗어남", self.span()));
        }
        Ok(expr)
    }

    fn nested_expression(&mut self, parse: impl FnOnce(&mut Self) -> R<Expr>) -> R<Expr> {
        if self.expression_depth >= MAX_EXPRESSION_DEPTH {
            return Err(Diag::new("DEF.PARSE_NESTING", "정의식 중첩 hard ceiling을 벗어남", self.span()));
        }
        self.expression_depth += 1;
        let result = parse(self);
        self.expression_depth -= 1;
        result
    }

    fn note_expression_node(&mut self) -> R<()> {
        if self.expression_nodes >= MAX_EXPR_NODES {
            return Err(Diag::new("DEF.PARSE_NESTING", format!("정의식이 {MAX_EXPR_NODES} AST node hard ceiling을 넘음"), self.span()));
        }
        self.expression_nodes += 1;
        Ok(())
    }

    fn expression(&mut self) -> R<Expr> {
        let mut v = vec![self.and()?];
        while self.is_kw("or") {
            self.next();
            v.push(self.and()?);
        }
        if v.len() == 1 {
            Ok(v.pop().unwrap())
        } else {
            self.note_expression_node()?;
            Ok(Expr::Or(v))
        }
    }
    fn and(&mut self) -> R<Expr> {
        let mut v = vec![self.not()?];
        while self.is_kw("and") {
            self.next();
            v.push(self.not()?);
        }
        if v.len() == 1 {
            Ok(v.pop().unwrap())
        } else {
            self.note_expression_node()?;
            Ok(Expr::And(v))
        }
    }
    fn not(&mut self) -> R<Expr> {
        if self.is_kw("not") {
            self.next();
            return self.nested_expression(|parser| {
                let expr = parser.not()?;
                parser.note_expression_node()?;
                Ok(Expr::Not(Box::new(expr)))
            });
        }
        self.cmp()
    }
    fn cmp(&mut self) -> R<Expr> {
        let l = self.additive()?;
        for op in ["=", "!=", ">=", "<=", ">", "<"] {
            if self.eat_sym(op) {
                let r = self.additive()?;
                self.note_expression_node()?;
                return Ok(Expr::Cmp(op, Box::new(l), Box::new(r)));
            }
        }
        if self.is_kw("in") {
            self.next();
            self.expect_sym("(")?;
            let mut v = vec![];
            loop {
                v.push(self.unary()?);
                if !self.eat_sym(",") {
                    break;
                }
            }
            self.expect_sym(")")?;
            self.note_expression_node()?;
            return Ok(Expr::In(Box::new(l), v));
        }
        Ok(l)
    }
    fn assignments(&mut self) -> R<Vec<(String, Expr)>> {
        let mut values = vec![];
        loop {
            let field = self.ident()?;
            self.expect_sym("=")?;
            let value = self.additive()?;
            if ast_depth(&value) > MAX_AST_DEPTH {
                return Err(Diag::new("DEF.PARSE_NESTING", "대입식 AST 깊이 hard ceiling을 벗어남", self.span()));
            }
            values.push((field, value));
            if !self.eat_sym(",") {
                return Ok(values);
            }
        }
    }

    fn additive(&mut self) -> R<Expr> {
        let mut l = self.multiplicative()?;
        loop {
            let sp = self.span();
            let op = if self.eat_sym("+") {
                "+"
            } else if self.eat_sym("-") {
                "-"
            } else {
                return Ok(l);
            };
            let r = self.multiplicative()?;
            self.note_expression_node()?;
            l = Expr::Arith(op, Box::new(l), Box::new(r), sp);
        }
    }

    fn multiplicative(&mut self) -> R<Expr> {
        let mut l = self.unary()?;
        loop {
            let sp = self.span();
            let op = if self.eat_sym("*") {
                "*"
            } else if self.eat_sym("/") {
                "/"
            } else {
                return Ok(l);
            };
            let r = self.unary()?;
            self.note_expression_node()?;
            l = Expr::Arith(op, Box::new(l), Box::new(r), sp);
        }
    }
    // Keep latest-specific temporaries out of every recursive unary frame.
    fn latest(&mut self, sp: Span) -> R<Expr> {
        self.next();
        let resource = self.ident()?;
        let alias = self.ident()?;
        self.expect_kw("where")?;
        let where_ = self.expr()?;
        self.expect_kw("order")?;
        self.expect_kw("by")?;
        let order_by = self.unary()?;
        self.expect_kw("select")?;
        let select = self.unary()?;
        let otherwise = if self.is_kw("otherwise") {
            self.next();
            Some(Box::new(self.unary()?))
        } else {
            None
        };
        self.note_expression_node()?;
        Ok(Expr::Latest { resource, alias, where_: Box::new(where_), order_by: Box::new(order_by), select: Box::new(select), otherwise, span: sp })
    }

    fn unary(&mut self) -> R<Expr> {
        // Parentheses are the common recursive path. Keep the much larger
        // atom match's temporaries off the stack while descending into it.
        if self.eat_sym("(") {
            let e = self.expr()?;
            self.expect_sym(")")?;
            return Ok(e);
        }
        self.atom()
    }

    #[inline(never)]
    fn atom(&mut self) -> R<Expr> {
        let sp = self.span();
        match self.peek().clone() {
            Tok::Int(_) if matches!(self.toks.get(self.pos + 1), Some(Token { tok: Tok::Sym("."), .. })) => Err(Diag::new(
                "DEF.BAD_VALUE",
                "소수점이 있는 숫자 리터럴은 없음. Decimal 값은 따옴표 문자열로 씀(예: `total = \"0.00\"`, `price >= \"1.50\"`)",
                sp,
            )),
            Tok::Int(n) => {
                self.next();
                self.note_expression_node()?;
                Ok(Expr::Int(n, sp))
            }
            Tok::Str(s) => {
                self.next();
                self.note_expression_node()?;
                Ok(Expr::Str(s, sp))
            }
            Tok::Ident(s) if s == "null" => {
                self.next();
                self.note_expression_node()?;
                Ok(Expr::Null(sp))
            }
            Tok::Ident(s) if s == "true" || s == "false" => {
                self.next();
                self.note_expression_node()?;
                Ok(Expr::Bool(s == "true", sp))
            }
            Tok::Ident(s) if s == "now" => {
                self.next();
                self.note_expression_node()?;
                Ok(Expr::Now(sp))
            }
            Tok::Ident(s) if s == "exists" => {
                self.next();
                let r = self.ident()?;
                self.expect_kw("where")?;
                let condition = self.expr()?;
                self.note_expression_node()?;
                Ok(Expr::Exists(r, Box::new(condition), sp))
            }
            Tok::Ident(s) if s == "latest" => self.latest(sp),
            Tok::Ident(s) => {
                self.next();
                if self.is_sym("(") {
                    let args = self.call_args()?;
                    self.note_expression_node()?;
                    return Ok(Expr::Call(s, args, sp));
                }
                let mut path = vec![s];
                while self.eat_sym(".") {
                    path.push(self.ident()?);
                }
                self.note_expression_node()?;
                Ok(Expr::Path(path, sp))
            }
            _ => self.err("식"),
        }
    }
}

fn ast_depth(root: &Expr) -> usize {
    let mut max_depth = 0;
    let mut pending = vec![(root, 0usize)];
    while let Some((expr, depth)) = pending.pop() {
        match expr {
            Expr::Or(children) | Expr::And(children) | Expr::Call(_, children, _) => {
                let child_depth = depth + 1;
                max_depth = max_depth.max(child_depth);
                pending.extend(children.iter().map(|child| (child, child_depth)));
            }
            Expr::Not(child) | Expr::Exists(_, child, _) => {
                let child_depth = depth + 1;
                max_depth = max_depth.max(child_depth);
                pending.push((child, child_depth));
            }
            Expr::Latest { where_, order_by, select, otherwise, .. } => {
                let child_depth = depth + 1;
                max_depth = max_depth.max(child_depth);
                pending.push((where_, child_depth));
                pending.push((order_by, child_depth));
                pending.push((select, child_depth));
                if let Some(otherwise) = otherwise {
                    pending.push((otherwise, child_depth));
                }
            }
            Expr::Cmp(_, left, right) | Expr::Arith(_, left, right, _) => {
                let child_depth = depth + 1;
                max_depth = max_depth.max(child_depth);
                pending.push((left, child_depth));
                pending.push((right, child_depth));
            }
            Expr::In(left, items) => {
                let child_depth = depth + 1;
                max_depth = max_depth.max(child_depth);
                pending.push((left, child_depth));
                pending.extend(items.iter().map(|item| (item, child_depth)));
            }
            Expr::Path(_, _) | Expr::Null(_) | Expr::Now(_) | Expr::Int(..) | Expr::Bool(..) | Expr::Str(..) => {}
        }
    }
    max_depth
}
