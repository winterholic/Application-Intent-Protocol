//! Registry of the definition diagnostics of the product path (`aip service check`).
//!
//! The compiler reports `code`, a message and a position. What a code means, how to repair it and a
//! definition that shows the repaired form live here so that a caller (a person or an AI) can act on
//! the output without reading the compiler. `aip explain-code <CODE>` prints an entry, and
//! `Diag::json` points to it. A published code keeps its meaning; `tests/diagnostics.rs` checks that
//! every code the sources can emit is registered and that every example is valid.

/// One registered diagnostic code.
#[derive(Debug, Clone, Copy)]
pub struct Info {
    pub code: &'static str,
    /// One line, what the code says.
    pub title: &'static str,
    /// Why it is rejected and when it occurs.
    pub explain: &'static str,
    /// How to repair it.
    pub fix: &'static str,
    /// A definition (`.aip` text) that is accepted and shows the repaired form; empty when the fix
    /// is not a change of the definition text.
    pub example: &'static str,
    /// Whether the compiler still emits the code. A retired code stays in the registry for good: a published code is
    /// never deleted and its string is never reused for another meaning.
    pub status: Status,
    /// The release that first emitted the code. Only set when it is known; the history before this field was not recorded.
    pub since: Option<&'static str>,
    /// The code that reports the same input now, for a retired code.
    pub replaced_by: Option<&'static str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Active,
    Retired,
}

impl Status {
    pub fn name(self) -> &'static str {
        match self {
            Status::Active => "active",
            Status::Retired => "retired",
        }
    }
}

impl Info {
    /// `warning` for the advisories (`DEF.ADVISORY_*`, the definition is accepted), `error` for every other code.
    pub fn severity(&self) -> &'static str {
        if self.code.starts_with("DEF.ADVISORY_") {
            "warning"
        } else {
            "error"
        }
    }

    /// One entry of `aip diagnostics --area def --json`. `since` and `replacedBy` appear only when they are known.
    pub fn json(&self) -> serde_json::Value {
        let mut m = serde_json::Map::new();
        for (k, v) in [("code", self.code), ("title", self.title), ("explain", self.explain), ("fix", self.fix), ("example", self.example)] {
            m.insert(k.into(), v.into());
        }
        m.insert("severity".into(), self.severity().into());
        m.insert("status".into(), self.status.name().into());
        if let Some(since) = self.since {
            m.insert("since".into(), since.into());
        }
        if let Some(code) = self.replaced_by {
            m.insert("replacedBy".into(), code.into());
        }
        m.into()
    }
}

const fn i(code: &'static str, title: &'static str, explain: &'static str, fix: &'static str, example: &'static str) -> Info {
    Info { code, title, explain, fix, example, status: Status::Active, since: None, replaced_by: None }
}

/// A minimal valid base used by examples that only need to show one construct.
macro_rules! base {
    () => {
        "actor Member\nresource Member { fields { id: Id; name: Text } }\n"
    };
}

pub fn lookup(code: &str) -> Option<&'static Info> {
    REGISTRY.iter().find(|c| c.code == code)
}

pub fn all() -> &'static [Info] {
    REGISTRY
}

/// Plain text for `aip explain-code`.
pub fn render_text(c: &Info) -> String {
    let mut out = format!("{}  definition diagnostic  {}\n\nwhy:\n  {}\n\nfix:\n  {}\n", c.code, c.title, c.explain, c.fix);
    if !c.example.is_empty() {
        out.push_str("\nexample (an accepted definition in the .aip form):\n");
        for l in c.example.lines() {
            out.push_str(&format!("  {l}\n"));
        }
    }
    out
}

/// `spec/definition-diagnostics.md`, generated; `tests/diagnostics.rs` keeps it equal to the registry.
pub fn render_markdown() -> String {
    let mut out = String::from(
        "# 제품 정의 진단 코드\n\n\
         > 이 문서는 `engine/aip-definition/src/codes.rs`의 레지스트리에서 생성된다. 손으로 고치지 않는다. 다시 만들려면 `AIP_UPDATE_GOLDEN=1 cargo test --locked -p aip-cli --test reference_docs`를 실행한다.\n\n\
         `aip service check`(와 정의를 읽는 모든 제품 명령)가 `DEF.INVALID_DEFINITION`과 함께 돌려주는 진단의 코드다. 각 진단은 도구가 분기에 쓸 수 있는 기계 필드 `code`, `severity`, `line`, `column`과, 사람을 위한 설명 필드 `message`, `help`, `scope`, `explain`(`aip explain-code <CODE>`)을 가진다. 위치가 있으면 `located: true`와 `anchor`(`line:<줄>:col:<열>`)가, 위치가 없는 진단(정의 전체에서 나온 것)에는 `located: false`와 좌표 0:0이 붙는다. `scopePath`는 `scope`를 선언 경로의 조각 배열로 준 것이다. 메시지 문장은 계약이 아니고 코드가 계약이다. 한 번 공개된 코드는 의미를 바꾸지 않고, 삭제하지 않는다(더 내지 않는 코드는 `status: retired`로 레지스트리에 남는다). 필드별 명세는 `plan-docs/stabilization-20261122/diagnostics-fields.md`다.\n\n\
         모든 AIP 오류 코드는 `영역.이름` 형식이다. 이 문서의 영역은 `DEF`(제품 정의 검사기)이고, 제품 HTTP API의 `WIRE` 코드는 [wire-errors.md](wire-errors.md), PoC 언어와 런타임의 `POC` 코드는 [diagnostics.md](diagnostics.md)에 있다. 세 영역은 `aip explain-code`와 `aip diagnostics`로 함께 조회한다. 2026-10-13 이전에는 접두 없는 이름(`DEF.UNKNOWN_FIELD`)이었고 제품 wire 코드와 이름이 겹쳤다.\n",
    );
    for c in REGISTRY {
        out.push_str(&format!("\n### `{}`\n\n{}\n\n- 원인: {}\n- 수정: {}\n", c.code, c.title, c.explain, c.fix));
        if !c.example.is_empty() {
            out.push_str("\n```aip\n");
            out.push_str(c.example);
            out.push_str("```\n");
        }
    }
    out
}

/// Keys each block accepts, by the block name the parser uses in `DEF.PARSE_UNKNOWN_KEY`.
/// `tests/diagnostics.rs` checks every key against the parser source.
pub const BLOCK_KEYS: &[(&str, &[&str])] = &[
    ("선언", &["enum", "actor", "predicate", "access", "limit", "budget", "error", "resource", "operation"]),
    ("resource", &["fields", "rows", "field", "expose", "aggregate", "transition", "unique", "check", "invariant", "extension", "docs"]),
    (
        "expose read",
        &[
            "select",
            "refIds",
            "report",
            "reportSum",
            "reportFilter",
            "window",
            "relationFilter",
            "relationSort",
            "filter",
            "sort",
            "traverse",
            "budget",
        ],
    ),
    ("budget", &["rows", "depth", "deadline", "cost", "offset", "cursor", "nullableCursor", "booleanFilter", "windowRows"]),
    ("traverse", &["select", "sort", "limit"]),
    ("aggregate", &["input", "source", "sourceAccess", "groupKey", "where", "callerFilter", "rowOutput", "release"]),
    ("extension", &["input", "output", "access", "effect", "deadline", "implementation", "internal"]),
    (
        "operation",
        &[
            "input",
            "output",
            "chunk",
            "maxChunks",
            "maxBytes",
            "allow",
            "access",
            "effect",
            "deadline",
            "implementation",
            "internal",
            "native",
            "priority",
            "queue",
            "workflow",
            "require",
        ],
    ),
    ("workflow", &["expire", "failure", "step", "result"]),
    ("workflow step", &["after", "operation", "each", "with", "wait", "payload", "allow", "when", "compensate"]),
    ("native keyed", &["key", "path", "predicate"]),
    ("transition", &["from", "to", "delete", "input", "patch", "expect", "allow", "repeat", "require"]),
    ("transition effect", &["create", "update", "delete", "notify"]),
    ("expose apply", &["target", "bulk", "targetAccess", "sameScope", "internal"]),
    ("expose create", &["allow", "fields"]),
    ("expose compose", &["bulk", "sameScope", "transitions", "selfRow", "create"]),
    ("expose upsert", &["key", "onConflict"]),
    ("docs", &["summary", "visibility"]),
];

/// The allowed keys of a block, when the parser names the block in its message.
pub fn keys_of(block: &str) -> Option<&'static [&'static str]> {
    BLOCK_KEYS.iter().find(|(b, _)| *b == block).map(|(_, k)| *k)
}

pub static REGISTRY: &[Info] = &[
    i("DEF.ADVISORY_ENCRYPTION_RUNTIME_DISABLED", "encrypted definitions cannot yet be deployed", "Encryption metadata is normalized for schema planning, but runtime listeners and migrations still refuse it.", "Keep the encryption modifier. Complete the storage and journal integration before deployment; do not switch sensitive fields to plaintext.", ""),
    // Proposed encryption syntax: the runtime remains fail-closed until storage integration.
    i("DEF.ENCRYPTED_MISSING_SCOPE", "encryption requires an explicit scope", "The encrypted modifier has no scope option.", "Use encrypted(scope: service) or a required reference field; storage integration remains gated.", ""),
    i("DEF.ENCRYPTED_BAD_OPTION", "invalid encryption option", "Only scope and lookup: eq are recognized encryption options.", "Remove unknown options and use lookup: eq for planned equality lookup.", ""),
    i("DEF.ENCRYPTED_REDUNDANT_OPTION", "duplicate encryption option", "An encryption modifier or one of its options appears more than once.", "Declare encrypted once, and each option once.", ""),
    i("DEF.ENCRYPTED_LOCATION_FORBIDDEN", "encryption is restricted to resource fields", "An encrypted type appears in an operation, extension, predicate or aggregate contract.", "Keep sensitive values in resource fields. Job input encryption needs a separate lifecycle contract.", ""),
    i("DEF.ENCRYPTED_DEFAULT_DB_FORBIDDEN", "encrypted database defaults are unsupported", "The database cannot validate and seal a default through the product key boundary.", "Remove default database from the encrypted field.", ""),
    i("DEF.ENCRYPTED_TYPE_UNSUPPORTED", "unsupported encrypted scalar", "Encrypted declarations support Text, Email, Url and Decimal. Id, references and other types cannot be encrypted.", "Use Text, Email, Url or Decimal. Runtime storage remains disabled until the encryption integration gate passes.", ""),
    i("DEF.ENCRYPTION_RUNTIME_UNAVAILABLE", "product encryption storage is not enabled", "The runtime cannot serve encryption metadata until product storage, reads and journals are integrated. Definition facts alone do not enable execution.", "Wait for WBS 8.18.3 through 8.18.5. Do not remove the modifier to store sensitive data as plaintext.", ""),
    i("DEF.ENCRYPTED_ID_FORBIDDEN", "an identity cannot be encrypted", "The id participates in references and authenticated cell identity.", "Keep id unencrypted.", ""),
    i("DEF.ENCRYPTED_REQUIRES_ID", "encrypted resources require an explicit id", "A stable row id is part of the authenticated cell identity.", "Declare an explicit id using the existing resource identity contract.", ""),
    i("DEF.ENCRYPTED_BAD_SCOPE", "invalid encryption scope reference", "A reference scope must name a required unencrypted resource reference in the same row.", "Use service or a required resource reference. Nullable and encrypted references cannot bind the scope.", ""),
    i("DEF.ENCRYPTED_AMBIGUOUS_OWNER", "owner scope is not unambiguous", "The resource is not the actor and does not have exactly one required unencrypted actor reference.", "Declare one required actor reference or choose an explicit reference scope.", ""),
    i("DEF.ENCRYPTED_UNIQUE_REQUIRES_LOOKUP", "encrypted uniqueness needs equality lookup", "A unique constraint includes an encrypted field without lookup: eq.", "Declare lookup: eq and pass the blind-index uniqueness and rotation gates before activation.", ""),
    i("DEF.ENCRYPTED_FILTER_FORBIDDEN", "unsupported encrypted filter", "Encrypted values do not support prefix, range, pattern or unindexed equality queries.", "Use only eq, in or nullable isNull with lookup: eq after runtime activation.", ""),
    i("DEF.ENCRYPTED_SORT_FORBIDDEN", "encrypted values cannot be sorted", "Ordering ciphertext does not implement plaintext ordering. This includes traverse-many sorting.", "Sort by a non-sensitive unencrypted field.", ""),
    i("DEF.ENCRYPTED_AGGREGATE_FORBIDDEN", "encrypted values cannot be aggregated", "An aggregate releases or groups by an encrypted value.", "Count permitted rows or aggregate a non-sensitive unencrypted field.", ""),
    i("DEF.ENCRYPTED_TRANSITION_VALUE_FORBIDDEN", "unsupported encrypted transition value", "A transition assigns or compares encrypted values through a static value, effect or expect field.", "Use caller patch values through the encryption write boundary. Do not put secrets in definitions.", ""),
    i("DEF.ENCRYPTED_MUTABLE_SCOPE", "an encryption scope reference is immutable", "A transition or update effect changes a reference that binds encrypted cells to their scope.", "Do not patch or assign the scope. Moving data across scopes needs an explicit resealing migration.", ""),
    i("DEF.ENCRYPTED_POLICY_EXPR_FORBIDDEN", "encrypted values cannot be used in expressions", "A policy or computed expression reads an encrypted field directly or through a reference.", "Use non-sensitive identity and authorization metadata in policies.", ""),
    // The envelope the service puts around diagnostics.
    i(
        "DEF.INVALID_DEFINITION",
        "the definition has errors",
        "`aip service check` and every command that loads a definition report this code with a `diagnostics` list; each entry has its own code, line, column and help. Nothing is generated or deployed from a definition with errors.",
        "Fix the diagnostics from the first one. Later entries are often consequences of an earlier one (see the `cascade` note in their help); check again after each repair.",
        "",
    ),
    // Source and file level.
    i(
        "DEF.SOURCE_TOO_LARGE",
        "the definition file is larger than the product limit",
        "A definition above the byte ceiling is rejected before it is read, so that checking cannot be used to exhaust memory.",
        "Split the application into resources of a smaller definition, or remove generated or commented-out text. The limits are listed in spec/definition-limits.md.",
        "",
    ),
    i(
        "DEF.TOKEN_LIMIT",
        "the definition has more tokens than the product limit",
        "A definition with more tokens than the ceiling is rejected at the position of the first token over the limit.",
        "Remove repetition: share a condition with a `predicate`, a visibility rule with `access`. The limits are listed in spec/definition-limits.md.",
        "",
    ),
    i(
        "DEF.POLICY_EXPANSION_LIMIT",
        "a policy path is longer than the expansion budget",
        "A row or field policy that follows references through too many fields is rejected, because the server expands it into one query.",
        "Shorten the path: put the condition on the nearer resource, or give the intermediate resource its own `predicate`.",
        "",
    ),
    // Lexer.
    i(
        "DEF.LEX_UNEXPECTED_CHAR",
        "a character that no token starts with",
        "The text contains a character the definition language does not use outside of a string.",
        "Remove the character, or put it inside a string literal (`\"...\"`). Comparison is `=` (not `==`); not-equal is `!=`.",
        "",
    ),
    i(
        "DEF.LEX_BAD_STRING",
        "a string literal is not closed or has an unsupported escape",
        "Strings are enclosed in double quotes on one line. Only the documented escapes are accepted.",
        "Close the string with `\"` on the same line and use only the supported escapes.",
        "",
    ),
    i(
        "DEF.LEX_NUMBER_RANGE",
        "an integer is outside the supported range",
        "Integers in a definition are 64-bit signed.",
        "Use a smaller number, or a `Decimal(p, s)` field when a value does not fit an Int.",
        "",
    ),
    i(
        "DEF.LEX_BAD_DURATION",
        "unknown unit in a duration",
        "A duration is an integer followed by one unit.",
        "Use `ms`, `s` or `m` after the integer, for example `250ms`, `2s`, `5m`.",
        concat!(
            base!(),
            "resource Note {\n  fields { id: Id; body: Text; owner: Member }\n  expose read { select id, body\n    budget { rows 10; depth 1; deadline 2s; cost 100 } }\n}\n"
        ),
    ),
    i(
        "DEF.LEX_DURATION_RANGE",
        "a duration does not fit in milliseconds",
        "Durations are stored as 64-bit milliseconds.",
        "Use a shorter duration; a request deadline above a few minutes is not useful.",
        "",
    ),
    // Parser.
    i(
        "DEF.PARSE_EXPECTED",
        "the parser expected another token here",
        "The text before this position is valid, but the token found cannot continue the declaration. The message names what was expected and what was found.",
        "Write the token the message names at the reported position. A syntax error stops the check, so errors further down appear only after this one is fixed.",
        concat!(base!(), "resource Note {\n  fields { id: Id; body: Text(1..500); owner: Member }\n}\n"),
    ),
    i(
        "DEF.PARSE_UNKNOWN_DECL",
        "a top-level word that starts no declaration",
        "A definition is a list of declarations. The first word of each must be one of the declaration keywords.",
        "Start the declaration with `enum`, `actor`, `predicate`, `access`, `limit`, `resource` or `operation`; check the spelling of the word reported. Every declaration is described in spec/definition-syntax.md.",
        "",
    ),
    i(
        "DEF.PARSE_UNKNOWN_KEY",
        "a key that the block does not accept",
        "Unknown keys are never ignored silently: a misspelled key would otherwise leave a policy or a limit out of the definition without a sign.",
        "Use one of the keys listed in the help. Every block and key is described in spec/definition-syntax.md.",
        concat!(
            base!(),
            "resource Note {\n  fields { id: Id; body: Text; owner: Member }\n  expose read { select id, body; sort id\n    budget { rows 10; depth 1; deadline 2s; cost 100 } }\n}\n"
        ),
    ),
    i(
        "DEF.PARSE_NESTING",
        "an expression is nested or large beyond the limit",
        "Expression depth and node count are bounded so that a definition cannot make the checker or the planner do unbounded work.",
        "Name the sub-condition with a `predicate` and call it, instead of nesting it.",
        "",
    ),
    // Host-language forms.
    i(
        "DEF.WRONG_BINDING",
        "the definition is not bound the official way in the host file",
        "In the embedded forms the block must be written with the official import and exactly one `aip` tagged template (TypeScript) or `aip(\"\"\"...\"\"\")` call (Python).",
        "Import the official module and write one block: `export const app = aip` followed by the template. The E examples in spec/definition-syntax.md and the form table in product/DEVELOPER-WORKFLOW.md show the official declaration boundary.",
        "",
    ),
    i(
        "DEF.NON_LITERAL",
        "the definition must be a literal in the host file",
        "A definition is checked statically, so it cannot be built, concatenated, called or generated at run time in the host language.",
        "Write the definition as one literal: no concatenation, function call, variable or conditional around the block.",
        "",
    ),
    i(
        "DEF.DYNAMIC_INTERPOLATION",
        "interpolation inside the definition",
        "`${...}` in a TypeScript template and f-strings in Python make the definition depend on run-time values.",
        "Remove the interpolation and write the value into the definition text.",
        "",
    ),
    i(
        "DEF.ESCAPE_UNSUPPORTED",
        "an escape sequence that the definition string does not support",
        "Host string escapes that would change what the checker reads are rejected.",
        "Write the character directly, or use a plain ASCII text.",
        "",
    ),
    i(
        "DEF.NO_BLOCK",
        "the host file has no definition block",
        "The host file was loaded as a definition but contains no `aip` block (embedded form) or `define(...)` call (host-literal form).",
        "Add one block, or load the correct file. Check the file name: `.e.ts`/`.e.py` are embedded forms, `.h.ts`/`.h.py` host-literal forms.",
        "",
    ),
    i(
        "DEF.MULTIPLE_BLOCKS",
        "more than one definition block in a file",
        "One file holds one definition, so there is exactly one contract per file.",
        "Keep one block per file; move the other resources into the same block.",
        "",
    ),
    i(
        "DEF.HOST_LEX",
        "the host file cannot be scanned",
        "The host-language text has an unclosed string or comment before the definition could be located.",
        "Close the string or comment reported.",
        "",
    ),
    i(
        "DEF.H_LITERAL_NESTING",
        "a host literal is nested beyond the limit",
        "The host-literal form is a data structure; its depth is bounded.",
        "Flatten the literal; move deep conditions into a `predicate`.",
        "",
    ),
    i(
        "DEF.H_SHAPE",
        "a host-literal value has the wrong shape",
        "In the host-literal form each key expects an object, string, integer, boolean or list. The message names the key and the shape expected.",
        "Replace the value with the shape the message names. The H examples and key table in spec/definition-syntax.md show the official declaration shape.",
        "",
    ),
    i(
        "DEF.WRONG_LANGUAGE",
        "a PoC program was given to the product checker",
        "The product commands (`aip service check/gen/serve`) read definitions of the product language (`resource`, `expose`, `transition`) in `.aip` files. A file with the extension `.aipoc` is a PoC program (`entity`, `command`, `query`), which has its own checker; reading it here would only report typos in a file that has none.",
        "Check a PoC program with `aip check`; if the file is a product definition, rename it to `.aip`.",
        "",
    ),
    i(
        "DEF.UNKNOWN_KEY",
        "a key that the object does not accept (host-literal form)",
        "As in `DEF.PARSE_UNKNOWN_KEY`: unknown keys are never ignored.",
        "Use one of the keys listed in the help.",
        "",
    ),
    i(
        "DEF.MISSING_ITEM",
        "a required part is missing",
        "Some declarations have no safe default, so the definition must say the value: there is no unlimited bulk size, no implicit aggregate source access, no implicit actor. A `transition` always needs `from` and `allow` (even a patch-only one) and at least one of `to`, `patch`, `delete`; `from` never defaults to \"any row\". The message names the missing part.",
        "Add the part the message names. For a transition that should be allowed on every row write `from true`.",
        concat!(
            base!(),
            "resource Note {\n  fields { id: Id; body: Text; owner: Member }\n  rows read when owner = actor\n  transition archive {\n    from body != \"\"\n    to body = \"\"\n    allow owner = actor\n  }\n  expose apply archive { target id; bulk maxRows 1 }\n}\n"
        ),
    ),
    i(
        "DEF.DUPLICATE",
        "a name or key is declared twice",
        "Names are unique in their block: declarations, fields, transitions, aggregates, invariants, parameters. A second declaration would make the first one unreachable. A resource's transitions and extensions share one name space, because `access` and the extension list both spell them `Resource.name`: `transition approve` and `extension write approve` clash, and one of them is renamed.",
        "Rename or remove one of the two; the first declaration is the one the message does not point to.",
        "",
    ),
    i(
        "DEF.AMBIGUOUS",
        "a name collides with a managed capability",
        "Resource names that equal a managed area of the server (for example messages or objects) would make a route mean two things.",
        "Rename the resource.",
        "",
    ),
    i(
        "DEF.AMBIGUOUS_NAME",
        "a name reads as both a field and a variable",
        "Inside a predicate a parameter and a field of `this` may share a spelling; the checker will not choose for you. `actor` is reserved in the same way: in a condition it always means the caller row, so a field named `actor` is reachable only as `this.actor`. The same holds for an `update` effect `f = f ± term` when the transition's own row also has a field `f`.",
        "Rename the parameter, or qualify the field with `this.`. In an `update` effect, `f = f ± term` names the target row's field on the left, so a field of the same name on the transition's own row must be renamed.",
        "",
    ),
    // Names and types.
    i(
        "DEF.UNKNOWN_TYPE",
        "a type that is not declared",
        "A field or parameter uses a type that is neither built in nor an `enum` or `resource` of this definition. Errors that depend on this field (its enum values, its policies) usually follow and disappear when it is fixed.",
        "Spell the type as declared: `Id`, `Uuid` (primary identity), `Text`, `Int`, `Bool`, `Json`, `Time`, `Date`, `Url`, `Email`, `Decimal(p,s)`, an `enum` or `resource` name, `X.Id`, with `?` for nullable. Declare the enum or resource if it is missing.",
        concat!(base!(), "enum Status { OPEN, CLOSED }\nresource Ticket {\n  fields { id: Id; status: Status; reporter: Member? }\n}\n"),
    ),
    i(
        "DEF.UNKNOWN_SYMBOL",
        "a predicate, resource, enum value or declaration that is not declared",
        "The name is used but nothing with that name exists at this place. The message says what kind of thing was expected.",
        "Declare it, or use the spelling of the existing one (the help offers close names when there are any).",
        concat!(base!(), "enum Status { OPEN, CLOSED }\nresource Ticket {\n  fields { id: Id; status: Status }\n  rows read when status = OPEN\n}\n"),
    ),
    i(
        "DEF.UNRESOLVED_NAME",
        "a name that is neither a field, a variable nor an enum value",
        "In an expression a bare name must be a field of the row, a parameter, `actor`, `this`, `now`, `null`, or a value of the enum that the other side of the comparison has. If the type of the other side is itself unknown, this error follows from it.",
        "Fix an earlier DEF.UNKNOWN_TYPE or DEF.DUPLICATE first. Otherwise spell the field or enum value as declared.",
        "",
    ),
    i(
        "DEF.UNKNOWN_FIELD",
        "a field that the resource does not have",
        "A select, filter, sort, policy or effect names a field the resource does not declare.",
        "Use a declared field (the help offers close names when there are any) or declare the field in `fields`.",
        concat!(
            base!(),
            "resource Note {\n  fields { id: Id; body: Text; owner: Member }\n  expose read { select id, body\n    budget { rows 10; depth 1; deadline 2s; cost 100 } }\n}\n"
        ),
    ),
    i(
        "DEF.UNKNOWN_RESOURCE",
        "a resource that is not declared",
        "A traverse or reference names a resource that this definition does not declare.",
        "Declare the resource or spell its name as declared.",
        "",
    ),
    i(
        "DEF.UNKNOWN_OPERATOR",
        "a filter operator that does not exist",
        "Filters are `field.operator`; the operators are fixed.",
        "Use `eq`, `in`, `isNull`, `gte`, `lte`, `gt`, `lt`, `prefix`, `contains` or `like`, whichever the field type supports (DEF.OP_TYPE_MISMATCH tells which).",
        "",
    ),
    i(
        "DEF.OP_TYPE_MISMATCH",
        "the operator is not defined for the type of the field",
        "For example `gte` needs an ordered type (Time, Date, Int, Decimal), `prefix`, `contains` and `like` need Text, `isNull` needs a nullable field, and Json or reference fields cannot be sorted.",
        "Use an operator that fits the type, or filter by another field.",
        "",
    ),
    i(
        "DEF.TYPE_MISMATCH",
        "the types do not fit",
        "Both sides of a comparison, an assignment, a predicate argument or an effect value must have the same type; conditions must be Bool. The message shows both types. An arithmetic assignment `f = f ± term` needs a non-null Int or Decimal target and a non-null term: an Int field takes an Int term, a Decimal(p,s) field takes an Int term or a Decimal term with scale <= s. A transition `input` parameter is Int or Decimal and never nullable.",
        "Change the value or the field so that the types are the same. A literal needs the form of its type (an enum value without quotes, a Text in quotes).",
        "",
    ),
    i(
        "DEF.NULL_COMPARE_NON_NULLABLE",
        "a field that can never be null is compared with null",
        "The comparison is always false (or always true), which is almost never what was meant.",
        "Declare the field nullable with `?` if null is a real state, otherwise remove the comparison.",
        concat!(base!(), "resource Club {\n  fields { id: Id; name: Text; school: Member? }\n  rows read when school = null\n}\n"),
    ),
    i(
        "DEF.BAD_VALUE",
        "a literal does not have the form of its type",
        "A Url, Email, Time, Date or Decimal literal must be written in its canonical form. A Decimal literal is a quoted string with exactly the declared scale or fewer digits (`\"0.00\"`, `\"-12.5\"`); a bare number (`0`, `0.00`) is not a Decimal literal and is rejected with this code.",
        "Write the literal as the message says, for example an absolute https URL, an RFC 3339 time or a quoted Decimal such as `\"0.00\"`.",
        concat!(
            base!(),
            "resource Invoice {\n  fields { id: Id; owner: Member; total: Decimal(10,2); paid: Bool }\n  rows read when owner = actor\n  transition reset { from paid = false; to total = \"0.00\"; allow owner = actor }\n  expose apply reset { target id; bulk maxRows 1 }\n}\n"
        ),
    ),
    i(
        "DEF.BAD_DEFAULT",
        "a field default that does not fit the field",
        "`default` gives a server-owned value to a create that leaves the field out. The value must fit the field exactly like an assignment written by hand: an enum variant of the field's enum, an `Int` inside its range, a `Bool`, a `Text` inside its length range, a quoted `Decimal` with the declared scale or fewer digits. `default now` needs a `Time` field; `default actor` needs a non-null reference to the `actor` resource. `default null` is never written: an omitted nullable field is already null.",
        "Write a literal of the field's type, use `now` on a `Time` field, or use `actor` on a non-null reference to the actor resource.",
        concat!(
            base!(),
            "resource Post {\n  fields { id: Id; author: Member default actor; createdAt: Time default now; views: Int(0..1000) default 0; title: Text }\n  rows read when true\n  expose create { allow true; fields title }\n}\n"
        ),
    ),
    i(
        "DEF.DEFAULT_NOT_ALLOWED",
        "`default` is not allowed here",
        "A field default is declared only on a resource field, one per field, and never on `id`, on an `encrypted` field, or together with `default database` (the database owns that value). Parameters, inputs and outputs cannot carry one.",
        "Remove the default, or move the rule to the field that may carry it. Use `default database` only for an adopted external column.",
        "",
    ),
    i(
        "DEF.BAD_DECIMAL_TYPE",
        "Decimal without precision and scale",
        "A Decimal column has an exact size; it has no default.",
        "Write `Decimal(p,s)`, for example `Decimal(12,2)`.",
        concat!(base!(), "resource Price {\n  fields { id: Id; amount: Decimal(12,2) }\n}\n"),
    ),
    i(
        "DEF.BAD_RANGE",
        "a range that cannot be satisfied or a value outside it",
        "A range such as `Text(1..100)` needs `lo <= hi`, and values assigned by a transition must lie inside the range of the field. An `Int` `input` of a transition needs a range whose lower bound is at least 1, because an arithmetic term is always positive.",
        "Fix the bounds or the value.",
        "",
    ),
    i(
        "DEF.ID_FIELD_NEEDS_REFERENCE",
        "a resource field declared as `X.Id`",
        "A field in `resource ... fields { }` is a database column. `club: Club` is a reference: a foreign key the database checks, joinable and traversable. `club: Club.Id` would be a bare number that merely happens to be a club id, with nothing keeping it valid. The language keeps one spelling for \"this row belongs to a club\", so the second is rejected. The primary key follows the same rule: it is `id: Id` and nothing else, so `id: Note.Id` is rejected too. `X.Id` stays valid where no column is involved: `input`, `access` parameters, operation inputs and outputs.",
        "Write `club: Club` (add `?` when it may be null). Adding the reference also adds a foreign key to the table. For the key, write `id: Id`.",
        concat!(base!(), "resource Club {\n  fields { id: Id; name: Text }\n}\nresource Note {\n  fields { id: Id; body: Text; club: Club }\n}\n"),
    ),
    i(
        "DEF.RESERVED_NAME",
        "a name the generated code cannot carry",
        "JavaScript reads `__proto__` as the prototype accessor, not as an ordinary key, so a resource, field, transition, operation or parameter with that name would silently vanish from generated descriptors and SDK objects, and every call that uses it would be refused.",
        "Rename it, for example `proto` or `protoField`.",
        concat!(base!(), "resource Note {\n  fields { id: Id; proto: Text }\n}\n"),
    ),
    i(
        "DEF.ARITH_NOT_ALLOWED",
        "arithmetic outside the one place it is allowed",
        "Only a transition `to` (or an `update` effect value) may change a number, written `field = field + term` or `field = field - term` with exactly one term: a positive integer literal, a positive decimal string literal, `input.name`, or a non-null numeric field of the same row (`this.g`). The term is always positive and the direction is the `+` or `-`: a negative or zero literal is refused here, and a negative or zero Decimal `input` or `this.g` value is refused at run time with `WIRE.BAD_VALUE`. Conditions never compute. PostgreSQL candidates additionally allow `field = field * term` with a positive Int term (Int or Decimal target), and `field = field / term` with a non-null Int target and positive Int term (truncation toward zero). Decimal division, second terms and COALESCE remain unsupported.",
        "Move the arithmetic into a transition assignment with one term, or compare with a literal.",
        "",
    ),
    i(
        "DEF.ARITY_MISMATCH",
        "a predicate is called with the wrong number of arguments",
        "A predicate call passes exactly the parameters it declares.",
        "Pass one argument for each declared parameter, in order.",
        "",
    ),
    i(
        "DEF.THIS_IN_EXISTS",
        "`this` used where there is no row",
        "`this` is the row a policy is evaluated for; inside `exists ... where` the quantified row is named instead.",
        "Name the row explicitly through a predicate parameter.",
        "",
    ),
    // Policies and access.
    i(
        "DEF.ACCESS_MISMATCH",
        "an access used in a place it was not declared for",
        "`access name = totalOfVisible(R)` guards the aggregates declared in `R` that count rows of another resource grouped by the `groupKey` field pointing back to `R`. An aggregate declared in `Task` that counts `Comment` rows per task (`groupKey task`) uses `totalOfVisible(Task)`: the argument is the resource that declares the aggregate, not the one it counts. The check fails when the argument is another resource or when the aggregate has no `groupKey`.",
        "Pass the resource that declares the aggregate to `totalOfVisible`, and give the aggregate the `groupKey` of the field that points to it. For an aggregate without a `groupKey`, write a guard access with a parameter instead.",
        "",
    ),
    i(
        "DEF.BAD_CAPABILITY",
        "a capability name that is not valid",
        "Managed capability names are ASCII identifiers.",
        "Use letters, digits and `_`.",
        "",
    ),
    i(
        "DEF.POLICY_CYCLE",
        "predicates call each other in a cycle",
        "A policy is expanded into one query; a cycle has no end.",
        "Break the cycle: move the shared part into a third predicate that calls neither.",
        "",
    ),
    i(
        "DEF.POLICY_FIELD_NOT_FILTERABLE",
        "a field with a read policy cannot be filtered or sorted",
        "If a hidden value could be filtered or sorted on, the caller could infer it from which rows come back.",
        "Remove the field from `filter` and `sort`, or remove its `field ... read when` policy.",
        "",
    ),
    i(
        "DEF.POLICY_FIELD_NOT_USABLE_IN_TRANSITION",
        "a field with a read policy in a transition's `from`, the value of `to`, under `repeat unchanged`, or compared with an `input` value in `allow` or an effect `when`",
        "A caller who cannot read the field still sees the outcome of a transition: `WIRE.INVALID_STATE` when `from` is false, `unchanged` when the row already holds the target value, and a copied value when `to` reads the field into a visible one. Each of those would reveal the hidden value, so the definition is rejected. The same holds for `f = f ± term` when `f` or the term has a read policy: an out-of-range result would answer whether the hidden value is at least some chosen size. `allow` and an effect `when` may still read a hidden field, but not in one comparison (`cmp` or `in`) together with a caller `input.*` value: the caller could vary the input and find the value at which the answer flips. A write to a hidden field without `repeat unchanged` reveals nothing, so that stays valid.",
        "Express the condition on a field without a read policy, or remove the field's `field ... read when` policy. For a hidden target field, drop `repeat unchanged`.",
        "",
    ),
    i(
        "DEF.POLICY_FIELD_NOT_AGGREGATABLE",
        "a field with a read policy cannot be aggregated",
        "An aggregate such as `sum(field)` would reveal the hidden values.",
        "Aggregate another field, or remove the field policy.",
        "",
    ),
    // Read exposure.
    i(
        "DEF.AGG_NOT_SELECTABLE",
        "an aggregate that is not a per-row aggregate is selected",
        "Only aggregates with a `groupKey` give each row a value.",
        "Remove it from `select`, or give it a `groupKey` that points to this resource.",
        "",
    ),
    i(
        "DEF.TRAVERSE_NOT_EXPOSED",
        "traversing to a resource or field that is not exposed",
        "A traverse can read only what the child's own `expose read` selects.",
        "Add the field to the child's `expose read select`, or select another field.",
        "",
    ),
    i(
        "DEF.TRAVERSE_VIA_NOT_REF",
        "the `via` field does not reference this resource",
        "A one-to-many traverse follows a reference field of the child that points back.",
        "Name a field of the child whose type is this resource.",
        "",
    ),
    i(
        "DEF.TRAVERSE_MANY_AGGREGATE",
        "an aggregate inside a one-to-many traverse",
        "Aggregates in the children of a 1:N traverse are not supported yet.",
        "Select a plain field, or read the aggregate on the child resource itself.",
        "",
    ),
    i("DEF.BAD_LIMIT", "a traverse limit outside 1..1000", "Every traverse is bounded.", "Use a number from 1 to 1000.", ""),
    i(
        "DEF.BAD_BUDGET",
        "a budget or bulk size outside its range",
        "Budgets and bulk sizes have no unlimited default: they are positive and bounded.",
        "Use a positive number within the product limit.",
        "",
    ),
    i(
        "DEF.BAD_TARGET_ACCESS",
        "a target access mode outside the keyed delete contract",
        "`targetAccess allow` is limited to a delete transition exposed for exactly one `id` target with `bulk maxRows 1`.",
        "Use that exact keyed delete form, or omit `targetAccess` to retain the existing row-read policy.",
        "",
    ),
    i(
        "DEF.BUDGET_DEPTH_TOO_SMALL",
        "a traverse needs depth 2 or more",
        "The root is depth 1 and each traverse adds one.",
        "Set `depth 2` (or more) in `budget`.",
        "",
    ),
    i(
        "DEF.BUDGET_WIDENS_PRESET",
        "a budget override larger than its preset",
        "`budget Name { rows 500 }` in an `expose read` names a top-level `budget Name { .. }` preset and writes a limit over it. A preset is the ceiling a reviewer agreed to, so an override can only narrow `rows`, `depth`, `deadline`, `cost`, `offset` and `windowRows`. A larger value would widen the read without the preset changing.",
        "Use a value no larger than the preset's, or raise the limit in the preset itself so every read that uses it sees the change, or write the read's own inline `budget { .. }`. Switches (`cursor`, `nullableCursor`, `booleanFilter`) and an `offset` or `windowRows` the preset does not have can be added.",
        "",
    ),
    i(
        "DEF.CURSOR_SORT_NOT_SELECTED",
        "cursor paging needs the sort fields to be selected",
        "A cursor is built from the sort values of the last row.",
        "Add the sort fields to `select`, and make sure they have no field policy.",
        "",
    ),
    i(
        "DEF.CURSOR_NULLABLE_SORT",
        "cursor paging cannot sort on a nullable field",
        "Null ordering would make the page boundary ambiguous.",
        "Sort on a non-null field.",
        "",
    ),
    i(
        "DEF.CURSOR_ID_NOT_SELECTED",
        "cursor paging needs `id` selected",
        "`id` breaks ties between rows with equal sort values.",
        "Add `id` to `select`.",
        "",
    ),
    // Aggregates, extensions, effects.
    i(
        "DEF.GROUP_KEY_MISMATCH",
        "the groupKey does not reference the owning resource",
        "A per-row aggregate groups the source rows by the reference that points to the row it belongs to.",
        "Name a field of the source whose type is the owning resource.",
        "",
    ),
    i(
        "DEF.ACCESS_TARGET_NOT_EXPOSED",
        "an extension or job `access` names a transition that is not exposed",
        "A write extension or a job may call only a transition that the definition exposes with `expose apply`. A transition that is not exposed, or that does not exist, is not a grantable capability. Before this code existed the same condition was reported as DEF.UNKNOWN_SYMBOL, which also means other things.",
        "Add `expose apply <transition> { target id; bulk maxRows N }` to the resource, or remove the `access` entry, or name a transition that is exposed.",
        "actor Member\nresource Member { fields { id: Id } }\nresource Event {\n  fields { id: Id; member: Member; checked: Bool }\n  rows read when member = actor\n  transition mark { allow member = actor; from checked = false; to checked = true }\n  expose apply mark { target id; bulk maxRows 2 }\n  extension write run {\n    input { id: Event.Id }\n    output { id: Event.Id; count: Int }\n    access Event.mark\n    effect db\n    deadline 2s\n    implementation \"write.run\"\n  }\n}\n",
    ),
    i(
        "DEF.EXT_INPUT_UNBOUND",
        "an access input is not received by the extension",
        "An extension may use an access only if every input that access needs is an input of the extension with the same type.",
        "Add the input to the extension `input` block, with the same name and type.",
        "",
    ),
    i(
        "DEF.EFFECT_MISMATCH",
        "the declared effect does not fit the extension kind",
        "A read extension has `effect none`; a write extension has `effect db`.",
        "Change `effect` to the value the message names.",
        "",
    ),
    i(
        "DEF.UNSUPPORTED_EFFECT",
        "an effect that the executor cannot make atomic",
        "A transition cannot change the primary key of the locked row, and a many-row update needs a parent condition so that its scope is the row's own children.",
        "Follow the message: set only other fields, or add `parent = this.id` to the update.",
        "",
    ),
    i(
        "DEF.UNSUPPORTED_INVARIANT",
        "an invariant condition that cannot be enforced in the database",
        "An invariant is a unique index; it can use the fields of the row and literals, not time, the actor or sub-queries.",
        "Make the condition use only fields of the row and literals.",
        "",
    ),
    i(
        "DEF.MULTIPLE_ACTORS",
        "more than one `actor` declaration",
        "A definition names exactly one actor resource: the row of the caller that `actor` means in every condition. A second declaration used to replace the first silently, and every condition written for the first one then failed with unrelated field and type errors. The second declaration is now reported on its own, before those follow-on errors can arise.",
        "Keep one `actor Resource` line. If two kinds of callers exist, model them as one resource (for example with a role field) and write the difference in the conditions.",
        "actor Member\nresource Member { fields { id: Id; admin: Bool } rows read when id = actor }\n",
    ),
    i(
        "DEF.TRAVERSE_VIA_FORM",
        "`traverse ... via` is not written as `Child.field`",
        "A one-to-many `traverse` names the child resource and the reference field in it that points back: `traverse votes via Vote.record { select id; limit 10 }`. `via record` (the field alone) and `via Vote` (the resource alone) are not accepted.",
        "Write `via Child.field`, where `field` is the reference field of `Child` that points to this resource.",
        "actor Member\nresource Member { fields { id: Id } rows read when true }\nresource Record {\n  fields { id: Id; owner: Member }\n  rows read when owner = actor\n  expose read {\n    select id, owner\n    traverse votes via Vote.record { select id; limit 10 }\n    sort id\n    budget { rows 10; depth 2; deadline 2s; cost 100 }\n  }\n}\nresource Vote {\n  fields { id: Id; record: Record }\n  rows read when true\n  expose read { select id, record; sort id; budget { rows 10; depth 1; deadline 2s; cost 100 } }\n}\n",
    ),
    i(
        "DEF.UNSUPPORTED",
        "a form that the product does not support yet",
        "The construct is recognised but not executable. The message says which part and what is supported instead.",
        "Use the supported form named in the message.",
        "",
    ),
    // Options of the development checks.
    i(
        "DEF.BAD_OPTION",
        "a check option has the wrong type",
        "The options of the development checks are a small object.",
        "Pass `{ \"devChecks\": true }` or `{ \"devChecks\": false }`.",
        "",
    ),
    i("DEF.UNKNOWN_OPTION", "a check option that does not exist", "Unknown options are rejected, not ignored.", "Use only `devChecks`.", ""),
    i(
        "DEF.ADVISORY_UNREACHABLE_READ",
        "an expose read that no caller can reach (advisory)",
        "Not an error: the definition is accepted. An `expose read` without `budget` is only a target of another resource's `traverse`; when no resource traverses it, every read of it fails at run time with WIRE.NOT_ROOT_QUERYABLE. The usual cause is a forgotten `budget`.",
        "Add `budget { rows N; depth 1; deadline 2s; cost N }` to the `expose read` to make it readable on its own, or traverse it from the resource that should embed it.",
        concat!(
            base!(),
            "resource Note {\n  fields { id: Id; body: Text; owner: Member }\n  expose read { select id, body\n    budget { rows 10; depth 1; deadline 2s; cost 100 } }\n}\n"
        ),
    ),
    i(
        "DEF.ADVISORY_CREATE_DB_DEFAULT_POLICY",
        "create authorization depends on a database default (advisory)",
        "When a database-default field is omitted, its actual value may be available only after INSERT. The authorization terms independent of omitted fields are evaluated first, but the full policy can still fail after a database constraint has already been checked. This may disclose constraint conflicts before full authorization.",
        "Move authorization to caller-supplied values and existing authorized rows, or explicitly supply the required field under an appropriate create contract. Review the remaining disclosure risk for externally managed schemas.",
        "",
    ),
    i(
        "DEF.ADVISORY_HIDDEN_UNIQUE",
        "a uniqueness constraint includes a policy-hidden field (advisory)",
        "Not an error: the definition and error contract are unchanged. An authorized write can encounter a uniqueness conflict even when the existing row or field is hidden. A uniqueness conflict can disclose existence.",
        "Review which callers may write the constrained values and whether the unique key should be scoped to the tenant. Do not treat a uniqueness-protected value as secret merely because its field read policy hides it.",
        "",
    ),
    i(
        "DEF.ADVISORY_INT_JS_PRECISION",
        "an Int range exceeds the JavaScript safe integer domain (advisory)",
        "Not an error: PostgreSQL stores signed int64 and Python ordinary reads retain it, but TypeScript numbers cannot exactly represent every value outside ±(2^53-1). The typed decoder refuses such values rather than returning rounded integers.",
        "For number-based clients declare a safe Int range. Use an exact string representation if the full domain is required; a dedicated int64 wire type is not yet defined.",
        "",
    ),
    i(
        "DEF.ADVISORY_ABSENCE_POLICY",
        "a write whose condition needs another row to be absent (advisory)",
        "Not an error: the definition is accepted. A transition or create whose `allow`/`from` says `not exists ...` is decided on a snapshot, so two requests that change different rows could both pass it. The server therefore runs it in a SERIALIZABLE transaction and retries a collision, which costs more than the plain path.",
        "If the goal is uniqueness or a capacity, declare `unique a, b` or `limit name on X = atMost N where ...` with `invariant name per field`; the database enforces those directly and cheaper. Keep the `not exists` rule when it expresses something those cannot.",
        "",
    ),
    i(
        "DEF.ADVISORY_EFFECT_NO_LOWER_BOUND",
        "an update effect that subtracts from a field with no lower bound (advisory)",
        "Not an error: the definition is accepted. An `update ... { f = f - term }` effect changes a row the transition does not lock first. An Int field with a `range` is checked after the update and a result outside the range rolls everything back; a Decimal field has no range, so nothing keeps it from going below zero. Two requests that each pass their own `from` can both commit and leave the target negative.",
        "Declare a `check` on the target resource that reads the field, for example `check balanceNotNegative when balance >= 0`. It is enforced before commit with `WIRE.CHECK_FAILED`.",
        "",
    ),
    i(
        "DEF.ADVISORY_UNUSED_PREDICATE",
        "a predicate that nothing uses (advisory)",
        "Not an error: the definition is accepted. An unused predicate is usually a rule that was meant to be applied and is not.",
        "Use the predicate in a `rows read`, `field ... read`, `allow` or `access`, or remove it.",
        "",
    ),
    i(
        "DEF.CALLER_FILTER_POLICY_REQUIRED",
        "a caller-filtered aggregate does not require its source row policy",
        "A public count (`release count public`) and the other measures that are not covered by a row filter of their own do not hide the rows of the source resource's `rows read` policy from the caller's filter. A default `release count` applies `rows read` and is not affected. With `callerFilter read` the caller's filter is added to the aggregate's own `where`, so a caller could count the rows that match a value in a field of rows it cannot read, one value at a time. When the source has a `rows read` policy, the aggregate's `where` must therefore imply that policy: the whole policy, or one branch of a policy written as `A or B`, appears as an AND term of `where`, written the same way. Before 1.0 this was only the advisory `DEF.ADVISORY_CALLER_FILTER_POLICY` under `--dev-checks`, and only when `where` was missing.",
        "Repeat the source's `rows read` condition in the aggregate's `where`, alone or as an AND term (`where owner = actor and amount > 0`). When the policy is `A or B`, `where B` is enough. Or use `callerFilter none`, or drop `public` so the count applies `rows read` itself.",
        "actor Member\naccess allMembers(a: Member) = true\nresource Member {\n  fields { id: Uuid; owner: Member; name: Text(1..100) }\n  rows read when owner = actor\n  aggregate nameCount: Int {\n    source Member\n    sourceAccess allMembers(actor)\n    where owner = actor\n    callerFilter read\n    rowOutput none\n    release count public\n  }\n  expose aggregate nameCount\n}\n",
    ),
    i(
        "DEF.ADVISORY_TENANT_UNSCOPED_READ",
        "a `rows read` that does not tie a tenant field to the actor (advisory)",
        "Not an error: the definition is accepted. AIP has no automatic tenant isolation (product/SUPPORT.md 13); the organisation boundary is a condition you write in every resource. A field is a tenant field when it has the same name and target as a reference field of the actor resource (`Task.org: Org` next to `Member.org: Org`) and some policy of the definition compares it with the actor (`rows read when org = actor.org`, or `rows read when id = actor.org` on the tenant resource): a field that no policy ties to the actor, such as a role group, is an attribute and is left alone. When the `rows read` of a resource with a tenant field neither compares that field with `actor.<field>` nor ties the row to the actor itself (`owner = actor`, `id = actor.id`), every caller reads the rows of every tenant the policy admits. Every branch of an `or` has to keep the tenant. A policy that contains `exists` and the policy `true` (see DEF.ADVISORY_PUBLIC_READ_TENANT_FIELD) are not judged here.",
        "Write the tenant condition into the policy: `rows read when org = actor.org and <the rest>`. When every branch of an `or` is meant to stay inside the tenant, write the condition in each branch. If the resource is shared across tenants on purpose, keep the policy and treat the advisory as read.",
        "actor Member\nresource Org {\n  fields { id: Id; name: Text }\n  rows read when id = actor.org\n}\nresource Member {\n  fields { id: Id; org: Org; name: Text }\n  rows read when org = actor.org\n}\nresource Note {\n  fields { id: Id; org: Org; body: Text; published: Bool }\n  rows read when published\n}\n",
    ),
    i(
        "DEF.ADVISORY_TENANT_UNSCOPED_COUNT",
        "a count that can be called on its own counts the rows of every tenant (advisory)",
        "Not an error: the definition is accepted and the response value is unchanged. A public count (`release count public`) does not apply the source's `rows read` policy (the public count contract); a default `release count` applies it and is not judged here. When the source resource has a tenant field (the same name and target as a reference field of the actor resource, tied to the actor by some policy of the definition, as described at DEF.ADVISORY_TENANT_UNSCOPED_READ), the source's own `rows read` keeps the tenant, and the aggregate is exposed with `expose aggregate`, a caller can read it as a standalone aggregate and the count includes the rows of other tenants whenever `where` does not tie the tenant field to the actor. A `where` that reads the caller's `input` is reported by DEF.ADVISORY_PUBLIC_COUNT_INPUT, a count without `where` by DEF.ADVISORY_PUBLIC_COUNT, and a source whose own policy forgets the tenant by DEF.ADVISORY_TENANT_UNSCOPED_READ. `sum`, `min` and `max` apply `rows read` and are not judged.",
        "Drop `public` so the count applies `rows read`, or add `org = actor.org` (with the field name of the source) to `where` as an AND term. If the figure is a platform-wide statistic on purpose, keep the definition and treat the number as public.",
        "actor Member\nresource Org {\n  fields { id: Id; name: Text }\n  rows read when id = actor.org\n}\nresource Member {\n  fields { id: Id; org: Org; name: Text }\n  rows read when org = actor.org\n  aggregate openNotes: Int {\n    source Note\n    sourceAccess anyone(actor)\n    where open = true\n    callerFilter none\n    rowOutput none\n    release count public\n  }\n  expose aggregate openNotes\n}\naccess anyone(a: Member) = true\nresource Note {\n  fields { id: Id; org: Org; body: Text; open: Bool }\n  rows read when org = actor.org\n}\n",
    ),
    i(
        "DEF.ADVISORY_WRITE_WIDER_THAN_READ",
        "a write that can leave the caller's own view (advisory)",
        "Not an error: the definition is accepted. Two cases. (1) `expose create` has an `allow` that does not require every AND term of the resource's `rows read`, so a caller can create a row that the same caller then cannot read. A term is not reported when the caller does not choose what it reads (a field the database fills, or the caller alone: `actor.admin`), or when the created row is held to it anyway: a created reference must be readable, so `org = actor.org` is guaranteed when the `org` rows are limited to `actor.org`, and `video.is_deleted = false` when the `rows read` of `Video` contains it. (2) A transition that is exposed with `patch` lets the caller change the tenant field itself, and the rows of the tenant resource are not limited to `actor.<field>`, so a row can be moved to another tenant and out of the caller's view. A transition is applied to the rows the caller can read; `patch` values are not checked against `rows read` afterwards.",
        "Add the missing term to the `allow` (`allow org = actor.org and ...`), or limit the tenant resource's `rows read` to the caller's own tenant, or remove the tenant field from `patch`. If the caller is meant to hand rows over or to submit rows it cannot read back (an inbox), keep the definition and treat the advisory as read.",
        "actor Member\nresource Org {\n  fields { id: Id; name: Text }\n  rows read when true\n}\nresource Member {\n  fields { id: Id; org: Org; name: Text }\n  rows read when org = actor.org\n}\nresource Note {\n  fields { id: Id; org: Org; body: Text }\n  rows read when org = actor.org\n  expose create { allow body != \"\"; fields org, body }\n}\n",
    ),
    i(
        "DEF.ADVISORY_PUBLIC_READ_TENANT_FIELD",
        "a `rows read when true` on rows that belong to a tenant (advisory)",
        "Not an error: the definition is accepted. `rows read when true` lets every caller read every row. The resource also has a tenant field (same name and target as a reference field of the actor resource, and another policy of the definition compares it with the actor, as described at DEF.ADVISORY_TENANT_UNSCOPED_READ), which usually means the rows are the data of one organisation and every organisation can read them.",
        "Use `rows read when org = actor.org` (with the field name of the resource). If the rows are public on purpose, such as a catalogue, keep `true` and treat the advisory as read.",
        "actor Member\nresource Org {\n  fields { id: Id; name: Text }\n  rows read when id = actor.org\n}\nresource Member {\n  fields { id: Id; org: Org; name: Text }\n  rows read when org = actor.org\n}\nresource Note {\n  fields { id: Id; org: Org; body: Text }\n  rows read when true\n}\n",
    ),
    i(
        "DEF.ADVISORY_PUBLIC_COUNT",
        "an explicit public count without `where` (advisory)",
        "Not an error: the definition is accepted. A default `release count` applies the source's `rows read` policy like `sum`, `min` and `max`, so it never reveals a hidden row. `release count public` is the explicit opt-in: it counts every row that `sourceAccess` and `where` select and does not apply `rows read`. Without `where` it also counts rows the caller cannot read, and the value changes when hidden rows are added. This advisory is reported for each such public count by every `aip service check`, with or without `--dev-checks`.",
        "If the broad count is intended, keep `public` and treat the number as public. Otherwise drop `public` (the count then applies `rows read`) or add the intended population to `where`. See \"공개 count 계약\" in spec/definition-syntax.md and product/SDK.md.",
        "",
    ),
    i(
        "DEF.ADVISORY_COUNT_SOURCE_UNREADABLE",
        "a count over a source without `rows read` is always 0 (advisory)",
        "Not an error: the definition is accepted. A default `release count` applies the source's `rows read` policy, and a resource without `rows read` denies every row, so the caller can read none of the counted rows and the count is always 0. Before the fail-closed count contract such a count returned the number of rows that `sourceAccess` selects; that population is now only available as an explicit public count.",
        "Give the source a `rows read` policy, or write `release count public` when the whole population selected by `sourceAccess` and `where` is meant to be public.",
        "",
    ),
    i(
        "DEF.ADVISORY_PUBLIC_COUNT_INPUT",
        "an explicit public count whose `where` reads the caller's `input` (advisory)",
        "Not an error: the definition is accepted and the response value is unchanged. A public count (`release count public`) does not apply the source's `rows read` policy, so a public count whose `where` compares a field with the caller's `input` (`where amount >= input.n`) counts rows the caller cannot read. The caller chooses the input, so repeated calls with different values (a binary search) reveal the distribution of a field of rows it cannot read. `sum`, `min` and `max` apply `rows read` and are not affected. Not reported when `where` already implies the source's `rows read` policy, when the source's policy is `true`, or when the `sourceAccess` guard receives every `input` that `where` reads (the guard then decides which values the caller may use; its body is not judged here). A count whose `where` has no `input` is a fixed population and gets no advisory unless `where` is missing (DEF.ADVISORY_PUBLIC_COUNT). Reported by every `aip service check`, with or without `--dev-checks`.",
        "If the count is meant to be public, keep it and treat the number as public. Otherwise drop `public` (a default count applies `rows read`), add the source's `rows read` condition to `where` as an AND term, pass the same `input` to the `sourceAccess` guard so it restricts the values, or release a `sum` over a 0/1 field instead.",
        "",
    ),
    i(
        "DEF.ADVISORY_REPEATED_POLICY",
        "the same policy expression written three times or more (advisory)",
        "Not an error: the definition is accepted and nothing changes. A compound (`and`/`or`) condition of a `rows read`, a transition `from` or `allow`, or an `expose create allow` is written out identically in three places or more, in one resource or across resources. The order of the `and`/`or` terms and of the two sides of `=` does not matter, a policy that already calls a predicate is not counted, and a policy with `exists` is not judged. Copies drift: one of them gets the tightened rule and the others keep the old one.",
        "Name the condition once: `predicate live(active: Bool, banned: Bool) = active = true and banned = false`, and write `from live(active, banned)` in each place. If the copies are separate rules that only look alike today, keep them and treat the advisory as read.",
        "actor Member\npredicate live(active: Bool, banned: Bool) = active = true and banned = false\nresource Member {\n  fields { id: Id; active: Bool; banned: Bool }\n  rows read when true\n  transition close { from live(active, banned); to active = false; allow true }\n  transition ban { from live(active, banned); to banned = true; allow true }\n  transition mute { from live(active, banned); to active = false; allow true }\n}\n",
    ),
];
