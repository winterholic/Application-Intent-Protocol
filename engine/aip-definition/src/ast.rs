use crate::diag::Span;

#[derive(Debug, Clone, Default)]
pub struct Spec {
    pub enums: Vec<EnumDecl>,
    pub actor: Option<(String, Span)>,
    pub predicates: Vec<Predicate>,
    pub accesses: Vec<Access>,
    pub limits: Vec<Limit>,
    pub resources: Vec<Resource>,
    pub operations: Vec<Extension>,
    /// `budget Name { .. }` presets. Expanded away by `preset::expand` before analysis.
    pub budgets: Vec<BudgetPreset>,
    /// `error NAME "message"`: declared typed business refusals. See `refusal.rs`.
    pub errors: Vec<ErrorDecl>,
}

#[derive(Debug, Clone)]
pub struct EnumDecl {
    pub name: String,
    pub variants: Vec<String>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct TypeRef {
    pub database_default: bool,
    /// `default <literal>`, `default now` or `default actor`: a value the server fills when a create omits the field.
    pub default: Option<FieldDefault>,
    pub encrypted: Option<Encryption>,
    pub name: String,
    pub id_of: bool,
    pub nullable: bool,
    pub range: Option<(i64, i64)>,
    pub decimal: Option<(u8, u8)>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum DefaultValue {
    Int(i64),
    /// A quoted literal: Text, Url, Email, Date or a Decimal string; the field type decides which.
    Text(String),
    Bool(bool),
    /// A bare enum variant name.
    Variant(String),
    Now,
    Actor,
}

#[derive(Debug, Clone)]
pub struct FieldDefault {
    pub value: DefaultValue,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct Encryption {
    pub scope: String,
    pub lookup_eq: bool,
    pub span: Span,
}

pub type Params = Vec<(String, TypeRef)>;

#[derive(Debug, Clone)]
pub struct Predicate {
    pub name: String,
    pub params: Params,
    pub body: Expr,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum AccessBody {
    TotalOfVisible(String, Span),
    Guard(Expr),
}

#[derive(Debug, Clone)]
pub struct Access {
    pub name: String,
    pub params: Params,
    pub body: AccessBody,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct Limit {
    pub name: String,
    pub on: String,
    pub at_most: i64,
    pub cond: Expr,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct Field {
    pub name: String,
    pub ty: TypeRef,
    pub on_delete: Option<RefAction>,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefAction {
    Cascade,
    Restrict,
    SetNull,
}

#[derive(Debug, Clone, Default)]
pub struct Budget {
    pub rows: Option<i64>,
    pub depth: Option<i64>,
    pub deadline_ms: Option<u64>,
    pub cost: Option<i64>,
    /// opt-in 최대 offset. 없으면 호출자의 offset 키는 거부된다.
    pub offset: Option<i64>,
    /// opt-in keyset cursor. 없으면 호출자의 after 키는 거부된다.
    pub cursor: bool,
    pub nullable_cursor: bool,
    pub boolean_filter: bool,
    /// opt-in 최대 window 입력 행 수. window 선언이 있으면 필수다.
    pub window_rows: Option<i64>,
    pub span: Span,
}

/// A named read budget declared at the top level; an `expose read` refers to it with `budget Name`.
#[derive(Debug, Clone)]
pub struct BudgetPreset {
    pub name: String,
    pub budget: Budget,
    pub span: Span,
}

/// `budget Name` or `budget Name { rows 50 }` inside an `expose read`. Only the keys written in the block are set.
#[derive(Debug, Clone)]
pub struct BudgetRef {
    pub name: String,
    pub overrides: Budget,
    pub span: Span,
}

/// `window name = fn [field] [partition a, b] order c [asc|desc], .. [rows N preceding | rows unbounded preceding]`.
/// 모든 작성 형식이 같은 구조로 모인다(문자열 형식은 같은 파서를 쓴다).
#[derive(Debug, Clone)]
pub struct WindowDecl {
    pub name: String,
    pub func: String,
    pub field: Option<(String, Span)>,
    pub partition: Vec<(String, Span)>,
    /// (필드, 내림차순)
    pub order: Vec<(String, bool, Span)>,
    /// `None`은 프레임 절 없음, `Some(None)`은 unbounded preceding, `Some(Some(n))`은 n preceding.
    pub frame: Option<Option<i64>>,
    pub span: Span,
}

pub type TraverseSelection = (String, Vec<(String, Span)>, Span);

/// 1:N traverse: 자식 resource의 `via` Ref 필드가 이 resource를 가리키는 행 목록.
#[derive(Debug, Clone)]
pub struct TraverseMany {
    pub name: String,
    pub child: String,
    pub via: String,
    pub select: Vec<(String, Span)>,
    /// (필드, 내림차순). 정의가 고정한다. 없으면 id 오름차순.
    pub sort: Option<(String, bool, Span)>,
    pub limit: Option<i64>,
    pub span: Span,
}

#[derive(Debug, Clone, Default)]
pub struct ExposeRead {
    pub select: Vec<(String, Span)>,
    /// 대상 행 가시성과 무관하게 원시 FK id를 공개하겠다고 선언한 Ref 필드(select 안에 있어야 한다).
    pub ref_ids: Vec<(String, Span)>,
    pub report: Vec<(String, Span)>,
    pub report_sum: Option<(String, Span)>,
    pub report_filter: Vec<(String, Span)>,
    pub windows: Vec<WindowDecl>,
    pub relation_filter: Vec<(String, Span)>,
    pub relation_sort: Vec<(String, Span)>,
    pub filter: Vec<(String, String, Span)>,
    pub sort: Vec<(String, Span)>,
    pub traverse: Vec<TraverseSelection>,
    pub traverse_many: Vec<TraverseMany>,
    pub budget: Option<Budget>,
    /// A named preset instead of an inline `budget`; replaced by `budget` in `preset::expand`.
    pub budget_ref: Option<BudgetRef>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum AccessRef {
    Name(String),
    Call(String, Vec<Expr>),
}

#[derive(Debug, Clone)]
pub struct Aggregate {
    pub name: String,
    pub ty: TypeRef,
    pub input: Params,
    pub source: Option<String>,
    pub source_access: Option<AccessRef>,
    pub group_key: Option<String>,
    pub where_: Option<Expr>,
    pub caller_filter: Option<String>,
    pub row_output: Option<String>,
    pub release: Option<String>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct Transition {
    pub name: String,
    /// 호출자가 증감량으로 넘기는 값(Int·Decimal만). `from`·`allow` 비교와 `f = f ± input.p`의 항으로만 쓴다.
    pub input: Params,
    /// 호출자가 값을 지정할 수 있는 필드. 타입·범위는 resource fields를 재사용한다.
    pub patch: Vec<(String, Span)>,
    /// 잠근 행과 NULL-safe 비교할 호출자의 이전 값. 선언된 키는 모두 필수다.
    pub expect: Vec<(String, Span)>,
    pub from: Expr,
    pub to: Vec<(String, Expr)>,
    pub delete: bool,
    pub allow: Expr,
    pub repeat: Option<(String, Span)>,
    pub effects: Vec<Effect>,
    /// `require cond else NAME` items, in declaration order. Checked only after `allow` passes.
    pub requires: Vec<Require>,
    pub span: Span,
}

/// 서버가 정의한 전이 효과. 값은 대상 행에서 서버가 계산한다(호출자 값 아님).
#[derive(Debug, Clone)]
pub enum Effect {
    Create {
        resource: String,
        /// Optional `when` guard, see [`Effect::Update::when`]. BIZ-01: every effect kind may carry one.
        when: Option<Expr>,
        values: Vec<(String, Expr)>,
        span: Span,
    },
    /// max_rows가 없으면 대상당 정확히 한 행, 있으면 부모 참조로 한정한 자식들을 상한 안에서 바꾼다.
    Update {
        resource: String,
        max_rows: Option<i64>,
        /// Optional condition evaluated against the transition's pre-state and the transition's declared `input`.
        when: Option<Expr>,
        matches: Vec<(String, Expr)>,
        values: Vec<(String, Expr)>,
        span: Span,
    },
    Delete {
        resource: String,
        max_rows: Option<i64>,
        when: Option<Expr>,
        matches: Vec<(String, Expr)>,
        span: Span,
    },
    Notify {
        to: Expr,
        topic: String,
        when: Option<Expr>,
        span: Span,
    },
}

#[derive(Debug, Clone)]
pub struct ExposeCreate {
    pub allow: Option<Expr>,
    pub fields: Vec<(String, Span)>,
    pub span: Span,
}

/// DATA-21: an explicit natural-key upsert. `key` must equal one declared `unique` (same order); on a visible conflict
/// the named transition is applied to the existing row. Both the create `allow` and the transition's own policy apply.
#[derive(Debug, Clone)]
pub struct ExposeUpsert {
    pub key: Vec<(String, Span)>,
    pub on_conflict: Option<(String, Span)>,
    pub span: Span,
}

/// W1 실험: 호출자가 항목별 단계를 조합하되, 허용 단계와 값 출처는 서버가 선언한다.
#[derive(Debug, Clone)]
pub struct ExposeCompose {
    pub bulk: Option<i64>,
    pub same_scope: Option<Expr>,
    pub transitions: Vec<(String, Span)>,
    pub creates: Vec<(String, Vec<Expr>, Span)>,
    /// 요청자 자신의 행: (actor를 가리키는 필드, 대상과 같아야 하는 범위 필드). 위임처럼 대상과 자기 행에 다른 단계를 쓸 때.
    pub self_row: Option<(String, String, Span)>,
    pub span: Span,
}

/// `expose apply a, b, c { .. }`: one block shared by several transitions; `preset::expand` turns it into one `ExposeApply` each.
#[derive(Debug, Clone)]
pub struct ExposeApplyGroup {
    pub transitions: Vec<(String, Span)>,
    pub template: ExposeApply,
}

#[derive(Debug, Clone)]
pub struct ExposeApply {
    pub transition: String,
    pub targets: Vec<(String, Span)>,
    pub bulk: Option<i64>,
    pub target_access: Option<String>,
    pub same_scope: Option<Expr>,
    /// Only an extension or job that lists the transition in `access` may apply it; /apply and its bundles refuse it.
    pub internal: bool,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct Extension {
    pub kind: String,
    pub name: String,
    pub input: Params,
    pub output: Params,
    pub access: Vec<(String, String)>,
    pub effect: String,
    pub deadline_ms: Option<u64>,
    pub implementation: String,
    pub allow: Option<Expr>,
    pub native_keyed: Option<NativeKeyed>,
    pub internal: bool,
    /// `operation stream` only: the typed shape of one streamed frame, and the stream's size limits.
    pub chunk: Params,
    pub max_chunks: Option<u64>,
    pub max_bytes: Option<u64>,
    /// `priority low|normal|high` on an `operation job`: claim order between declared levels.
    pub priority: Option<(String, Span)>,
    /// `queue name` on an `operation job`: the named queue the job runs in. Instances and worker pools choose which queues they serve.
    pub queue: Option<(String, Span)>,
    /// `workflow { ... }` on an `operation job`: a server-owned graph of independent durable jobs and signal waits.
    pub workflow: Option<Workflow>,
    /// `require cond else NAME` items of an operation, in declaration order. Checked only after `allow` passes.
    pub requires: Vec<Require>,
    pub span: Span,
}

/// A server-owned workflow declared on an `operation job`. Every step runs as an independent durable job (or waits for a
/// signal); the parent has no worker of its own.
#[derive(Debug, Clone)]
pub struct Workflow {
    /// Lifetime of the whole instance in milliseconds.
    pub expire_ms: Option<u64>,
    /// `failFast` (default) or `collect`.
    pub failure: Option<(String, Span)>,
    pub steps: Vec<WorkflowStep>,
    pub result: Vec<(String, Binding)>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct WorkflowStep {
    pub name: String,
    pub after: Vec<(String, Span)>,
    pub operation: Option<(String, Span)>,
    pub each: Option<WorkflowEach>,
    pub with: Vec<(String, Binding)>,
    pub wait: Option<WorkflowWait>,
    pub payload: Params,
    pub allow: Option<Expr>,
    /// BIZ-01: the step runs only when this condition over workflow input and `after` outputs holds; otherwise it is bypassed.
    pub when: Option<Expr>,
    /// FLOW-02: the undo to run when the workflow ends without success after this step succeeded.
    pub compensate: Option<WorkflowCompensate>,
    pub span: Span,
}

/// `compensate <operation> with { field: source; ... }`: the operation that undoes one step and where its inputs come from.
#[derive(Debug, Clone)]
pub struct WorkflowCompensate {
    pub operation: (String, Span),
    pub with: Vec<(String, Binding)>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct WorkflowEach {
    pub over: Binding,
    pub var: String,
    pub max: i64,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct WorkflowWait {
    pub signal: String,
    pub timeout_ms: u64,
    pub span: Span,
}

/// A value source inside a workflow: `input.x`, `step.field`, the `each` variable, or a literal.
#[derive(Debug, Clone)]
pub enum Binding {
    Path(Vec<String>, Span),
    Text(String, Span),
    Int(i64, Span),
    Bool(bool, Span),
}

impl Binding {
    pub fn span(&self) -> Span {
        match self {
            Binding::Path(_, s) | Binding::Text(_, s) | Binding::Int(_, s) | Binding::Bool(_, s) => *s,
        }
    }
}

#[derive(Debug, Clone)]
pub struct NativeKeyed {
    pub resource: String,
    pub key_input: String,
    pub key_field: String,
    pub projections: Vec<NativeProjection>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum NativeProjection {
    Path { output: String, path: Vec<String>, when: Option<String>, span: Span },
    Predicate { output: String, predicate: String, span: Span },
}

#[derive(Debug, Clone)]
pub struct Docs {
    pub summary: Option<String>,
    pub visibility: Option<String>,
    pub span: Span,
}

#[derive(Debug, Clone, Default)]
pub struct Resource {
    pub name: String,
    pub span: Span,
    pub fields: Vec<Field>,
    pub row_read: Option<Expr>,
    pub field_read: Vec<(String, Expr, Span)>,
    pub expose_read: Option<ExposeRead>,
    pub expose_aggregates: Vec<(String, Span)>,
    pub expose_apply: Vec<ExposeApply>,
    pub expose_apply_groups: Vec<ExposeApplyGroup>,
    pub expose_create: Option<ExposeCreate>,
    pub expose_compose: Option<ExposeCompose>,
    pub expose_upsert: Option<ExposeUpsert>,
    pub uniques: Vec<(Vec<(String, Span)>, Span)>,
    pub checks: Vec<(String, Expr, Span)>,
    pub aggregates: Vec<Aggregate>,
    pub transitions: Vec<Transition>,
    pub invariants: Vec<(String, String, Span)>,
    /// 커밋 시점에 검사하는 불변식 이름. 중간 상태(예: 관리자 교대 중 2명)를 허용한다.
    pub deferred_invariants: Vec<String>,
    pub extensions: Vec<Extension>,
    pub docs: Option<Docs>,
}

#[derive(Debug, Clone)]
pub enum Expr {
    Or(Vec<Expr>),
    And(Vec<Expr>),
    Not(Box<Expr>),
    Cmp(&'static str, Box<Expr>, Box<Expr>),
    In(Box<Expr>, Vec<Expr>),
    Path(Vec<String>, Span),
    /// The literals carry their position so that a diagnostic about one points at it.
    Null(Span),
    Now(Span),
    Int(i64, Span),
    Bool(bool, Span),
    Str(String, Span),
    Call(String, Vec<Expr>, Span),
    Exists(String, Box<Expr>, Span),
    /// Server-side scalar selection from the latest matching row. Only valid in update effect values and target matches.
    Latest {
        resource: String,
        alias: String,
        where_: Box<Expr>,
        order_by: Box<Expr>,
        select: Box<Expr>,
        otherwise: Option<Box<Expr>>,
        span: Span,
    },
    /// 산술식. 의미 검사는 전이 `to`와 update 효과의 자기 필드 대입만 받는다(덧셈·뺄셈 최대 4항, 곱셈·나눗셈 1항).
    Arith(&'static str, Box<Expr>, Box<Expr>, Span),
}

/// A top-level `error NAME "message"` declaration: a typed business refusal the server may return as `WIRE.RULE_REFUSED`.
#[derive(Debug, Clone)]
pub struct ErrorDecl {
    pub name: String,
    pub message: String,
    pub span: Span,
}

/// `require cond else NAME`: an extra condition of a transition or operation that carries a declared error.
#[derive(Debug, Clone)]
pub struct Require {
    pub cond: Expr,
    pub error: String,
    pub error_span: Span,
    pub span: Span,
}
