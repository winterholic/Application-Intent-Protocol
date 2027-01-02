# 제품 정의 진단 코드

> 이 문서는 `engine/aip-definition/src/codes.rs`의 레지스트리에서 생성된다. 손으로 고치지 않는다. 다시 만들려면 `AIP_UPDATE_GOLDEN=1 cargo test --locked -p aip-cli --test reference_docs`를 실행한다.

`aip service check`(와 정의를 읽는 모든 제품 명령)가 `DEF.INVALID_DEFINITION`과 함께 돌려주는 진단의 코드다. 각 진단은 도구가 분기에 쓸 수 있는 기계 필드 `code`, `severity`, `line`, `column`과, 사람을 위한 설명 필드 `message`, `help`, `scope`, `explain`(`aip explain-code <CODE>`)을 가진다. 위치가 있으면 `located: true`와 `anchor`(`line:<줄>:col:<열>`)가, 위치가 없는 진단(정의 전체에서 나온 것)에는 `located: false`와 좌표 0:0이 붙는다. `scopePath`는 `scope`를 선언 경로의 조각 배열로 준 것이다. 메시지 문장은 계약이 아니고 코드가 계약이다. 한 번 공개된 코드는 의미를 바꾸지 않고, 삭제하지 않는다(더 내지 않는 코드는 `status: retired`로 레지스트리에 남는다). 필드별 명세는 `plan-docs/stabilization-20261122/diagnostics-fields.md`다.

모든 AIP 오류 코드는 `영역.이름` 형식이다. 이 문서의 영역은 `DEF`(제품 정의 검사기)이고, 제품 HTTP API의 `WIRE` 코드는 [wire-errors.md](wire-errors.md), PoC 언어와 런타임의 `POC` 코드는 [diagnostics.md](diagnostics.md)에 있다. 세 영역은 `aip explain-code`와 `aip diagnostics`로 함께 조회한다. 2026-10-13 이전에는 접두 없는 이름(`DEF.UNKNOWN_FIELD`)이었고 제품 wire 코드와 이름이 겹쳤다.

### `DEF.ADVISORY_ENCRYPTION_RUNTIME_DISABLED`

encrypted definitions cannot yet be deployed

- 원인: Encryption metadata is normalized for schema planning, but runtime listeners and migrations still refuse it.
- 수정: Keep the encryption modifier. Complete the storage and journal integration before deployment; do not switch sensitive fields to plaintext.

### `DEF.ENCRYPTED_MISSING_SCOPE`

encryption requires an explicit scope

- 원인: The encrypted modifier has no scope option.
- 수정: Use encrypted(scope: service) or a required reference field; storage integration remains gated.

### `DEF.ENCRYPTED_BAD_OPTION`

invalid encryption option

- 원인: Only scope and lookup: eq are recognized encryption options.
- 수정: Remove unknown options and use lookup: eq for planned equality lookup.

### `DEF.ENCRYPTED_REDUNDANT_OPTION`

duplicate encryption option

- 원인: An encryption modifier or one of its options appears more than once.
- 수정: Declare encrypted once, and each option once.

### `DEF.ENCRYPTED_LOCATION_FORBIDDEN`

encryption is restricted to resource fields

- 원인: An encrypted type appears in an operation, extension, predicate or aggregate contract.
- 수정: Keep sensitive values in resource fields. Job input encryption needs a separate lifecycle contract.

### `DEF.ENCRYPTED_DEFAULT_DB_FORBIDDEN`

encrypted database defaults are unsupported

- 원인: The database cannot validate and seal a default through the product key boundary.
- 수정: Remove default database from the encrypted field.

### `DEF.ENCRYPTED_TYPE_UNSUPPORTED`

unsupported encrypted scalar

- 원인: Encrypted declarations support Text, Email, Url and Decimal. Id, references and other types cannot be encrypted.
- 수정: Use Text, Email, Url or Decimal. Runtime storage remains disabled until the encryption integration gate passes.

### `DEF.ENCRYPTION_RUNTIME_UNAVAILABLE`

product encryption storage is not enabled

- 원인: The runtime cannot serve encryption metadata until product storage, reads and journals are integrated. Definition facts alone do not enable execution.
- 수정: Wait for WBS 8.18.3 through 8.18.5. Do not remove the modifier to store sensitive data as plaintext.

### `DEF.ENCRYPTED_ID_FORBIDDEN`

an identity cannot be encrypted

- 원인: The id participates in references and authenticated cell identity.
- 수정: Keep id unencrypted.

### `DEF.ENCRYPTED_REQUIRES_ID`

encrypted resources require an explicit id

- 원인: A stable row id is part of the authenticated cell identity.
- 수정: Declare an explicit id using the existing resource identity contract.

### `DEF.ENCRYPTED_BAD_SCOPE`

invalid encryption scope reference

- 원인: A reference scope must name a required unencrypted resource reference in the same row.
- 수정: Use service or a required resource reference. Nullable and encrypted references cannot bind the scope.

### `DEF.ENCRYPTED_AMBIGUOUS_OWNER`

owner scope is not unambiguous

- 원인: The resource is not the actor and does not have exactly one required unencrypted actor reference.
- 수정: Declare one required actor reference or choose an explicit reference scope.

### `DEF.ENCRYPTED_UNIQUE_REQUIRES_LOOKUP`

encrypted uniqueness needs equality lookup

- 원인: A unique constraint includes an encrypted field without lookup: eq.
- 수정: Declare lookup: eq and pass the blind-index uniqueness and rotation gates before activation.

### `DEF.ENCRYPTED_FILTER_FORBIDDEN`

unsupported encrypted filter

- 원인: Encrypted values do not support prefix, range, pattern or unindexed equality queries.
- 수정: Use only eq, in or nullable isNull with lookup: eq after runtime activation.

### `DEF.ENCRYPTED_SORT_FORBIDDEN`

encrypted values cannot be sorted

- 원인: Ordering ciphertext does not implement plaintext ordering. This includes traverse-many sorting.
- 수정: Sort by a non-sensitive unencrypted field.

### `DEF.ENCRYPTED_AGGREGATE_FORBIDDEN`

encrypted values cannot be aggregated

- 원인: An aggregate releases or groups by an encrypted value.
- 수정: Count permitted rows or aggregate a non-sensitive unencrypted field.

### `DEF.ENCRYPTED_TRANSITION_VALUE_FORBIDDEN`

unsupported encrypted transition value

- 원인: A transition assigns or compares encrypted values through a static value, effect or expect field.
- 수정: Use caller patch values through the encryption write boundary. Do not put secrets in definitions.

### `DEF.ENCRYPTED_MUTABLE_SCOPE`

an encryption scope reference is immutable

- 원인: A transition or update effect changes a reference that binds encrypted cells to their scope.
- 수정: Do not patch or assign the scope. Moving data across scopes needs an explicit resealing migration.

### `DEF.ENCRYPTED_POLICY_EXPR_FORBIDDEN`

encrypted values cannot be used in expressions

- 원인: A policy or computed expression reads an encrypted field directly or through a reference.
- 수정: Use non-sensitive identity and authorization metadata in policies.

### `DEF.INVALID_DEFINITION`

the definition has errors

- 원인: `aip service check` and every command that loads a definition report this code with a `diagnostics` list; each entry has its own code, line, column and help. Nothing is generated or deployed from a definition with errors.
- 수정: Fix the diagnostics from the first one. Later entries are often consequences of an earlier one (see the `cascade` note in their help); check again after each repair.

### `DEF.SOURCE_TOO_LARGE`

the definition file is larger than the product limit

- 원인: A definition above the byte ceiling is rejected before it is read, so that checking cannot be used to exhaust memory.
- 수정: Split the application into resources of a smaller definition, or remove generated or commented-out text. The limits are listed in spec/definition-limits.md.

### `DEF.TOKEN_LIMIT`

the definition has more tokens than the product limit

- 원인: A definition with more tokens than the ceiling is rejected at the position of the first token over the limit.
- 수정: Remove repetition: share a condition with a `predicate`, a visibility rule with `access`. The limits are listed in spec/definition-limits.md.

### `DEF.POLICY_EXPANSION_LIMIT`

a policy path is longer than the expansion budget

- 원인: A row or field policy that follows references through too many fields is rejected, because the server expands it into one query.
- 수정: Shorten the path: put the condition on the nearer resource, or give the intermediate resource its own `predicate`.

### `DEF.LEX_UNEXPECTED_CHAR`

a character that no token starts with

- 원인: The text contains a character the definition language does not use outside of a string.
- 수정: Remove the character, or put it inside a string literal (`"..."`). Comparison is `=` (not `==`); not-equal is `!=`.

### `DEF.LEX_BAD_STRING`

a string literal is not closed or has an unsupported escape

- 원인: Strings are enclosed in double quotes on one line. Only the documented escapes are accepted.
- 수정: Close the string with `"` on the same line and use only the supported escapes.

### `DEF.LEX_NUMBER_RANGE`

an integer is outside the supported range

- 원인: Integers in a definition are 64-bit signed.
- 수정: Use a smaller number, or a `Decimal(p, s)` field when a value does not fit an Int.

### `DEF.LEX_BAD_DURATION`

unknown unit in a duration

- 원인: A duration is an integer followed by one unit.
- 수정: Use `ms`, `s` or `m` after the integer, for example `250ms`, `2s`, `5m`.

```aip
actor Member
resource Member { fields { id: Id; name: Text } }
resource Note {
  fields { id: Id; body: Text; owner: Member }
  expose read { select id, body
    budget { rows 10; depth 1; deadline 2s; cost 100 } }
}
```

### `DEF.LEX_DURATION_RANGE`

a duration does not fit in milliseconds

- 원인: Durations are stored as 64-bit milliseconds.
- 수정: Use a shorter duration; a request deadline above a few minutes is not useful.

### `DEF.PARSE_EXPECTED`

the parser expected another token here

- 원인: The text before this position is valid, but the token found cannot continue the declaration. The message names what was expected and what was found.
- 수정: Write the token the message names at the reported position. A syntax error stops the check, so errors further down appear only after this one is fixed.

```aip
actor Member
resource Member { fields { id: Id; name: Text } }
resource Note {
  fields { id: Id; body: Text(1..500); owner: Member }
}
```

### `DEF.PARSE_UNKNOWN_DECL`

a top-level word that starts no declaration

- 원인: A definition is a list of declarations. The first word of each must be one of the declaration keywords.
- 수정: Start the declaration with `enum`, `actor`, `predicate`, `access`, `limit`, `resource` or `operation`; check the spelling of the word reported. Every declaration is described in spec/definition-syntax.md.

### `DEF.PARSE_UNKNOWN_KEY`

a key that the block does not accept

- 원인: Unknown keys are never ignored silently: a misspelled key would otherwise leave a policy or a limit out of the definition without a sign.
- 수정: Use one of the keys listed in the help. Every block and key is described in spec/definition-syntax.md.

```aip
actor Member
resource Member { fields { id: Id; name: Text } }
resource Note {
  fields { id: Id; body: Text; owner: Member }
  expose read { select id, body; sort id
    budget { rows 10; depth 1; deadline 2s; cost 100 } }
}
```

### `DEF.PARSE_NESTING`

an expression is nested or large beyond the limit

- 원인: Expression depth and node count are bounded so that a definition cannot make the checker or the planner do unbounded work.
- 수정: Name the sub-condition with a `predicate` and call it, instead of nesting it.

### `DEF.WRONG_BINDING`

the definition is not bound the official way in the host file

- 원인: In the embedded forms the block must be written with the official import and exactly one `aip` tagged template (TypeScript) or `aip("""...""")` call (Python).
- 수정: Import the official module and write one block: `export const app = aip` followed by the template. The E examples in spec/definition-syntax.md and the form table in product/DEVELOPER-WORKFLOW.md show the official declaration boundary.

### `DEF.NON_LITERAL`

the definition must be a literal in the host file

- 원인: A definition is checked statically, so it cannot be built, concatenated, called or generated at run time in the host language.
- 수정: Write the definition as one literal: no concatenation, function call, variable or conditional around the block.

### `DEF.DYNAMIC_INTERPOLATION`

interpolation inside the definition

- 원인: `${...}` in a TypeScript template and f-strings in Python make the definition depend on run-time values.
- 수정: Remove the interpolation and write the value into the definition text.

### `DEF.ESCAPE_UNSUPPORTED`

an escape sequence that the definition string does not support

- 원인: Host string escapes that would change what the checker reads are rejected.
- 수정: Write the character directly, or use a plain ASCII text.

### `DEF.NO_BLOCK`

the host file has no definition block

- 원인: The host file was loaded as a definition but contains no `aip` block (embedded form) or `define(...)` call (host-literal form).
- 수정: Add one block, or load the correct file. Check the file name: `.e.ts`/`.e.py` are embedded forms, `.h.ts`/`.h.py` host-literal forms.

### `DEF.MULTIPLE_BLOCKS`

more than one definition block in a file

- 원인: One file holds one definition, so there is exactly one contract per file.
- 수정: Keep one block per file; move the other resources into the same block.

### `DEF.HOST_LEX`

the host file cannot be scanned

- 원인: The host-language text has an unclosed string or comment before the definition could be located.
- 수정: Close the string or comment reported.

### `DEF.H_LITERAL_NESTING`

a host literal is nested beyond the limit

- 원인: The host-literal form is a data structure; its depth is bounded.
- 수정: Flatten the literal; move deep conditions into a `predicate`.

### `DEF.H_SHAPE`

a host-literal value has the wrong shape

- 원인: In the host-literal form each key expects an object, string, integer, boolean or list. The message names the key and the shape expected.
- 수정: Replace the value with the shape the message names. The H examples and key table in spec/definition-syntax.md show the official declaration shape.

### `DEF.WRONG_LANGUAGE`

a PoC program was given to the product checker

- 원인: The product commands (`aip service check/gen/serve`) read definitions of the product language (`resource`, `expose`, `transition`) in `.aip` files. A file with the extension `.aipoc` is a PoC program (`entity`, `command`, `query`), which has its own checker; reading it here would only report typos in a file that has none.
- 수정: Check a PoC program with `aip check`; if the file is a product definition, rename it to `.aip`.

### `DEF.UNKNOWN_KEY`

a key that the object does not accept (host-literal form)

- 원인: As in `DEF.PARSE_UNKNOWN_KEY`: unknown keys are never ignored.
- 수정: Use one of the keys listed in the help.

### `DEF.MISSING_ITEM`

a required part is missing

- 원인: Some declarations have no safe default, so the definition must say the value: there is no unlimited bulk size, no implicit aggregate source access, no implicit actor. A `transition` always needs `from` and `allow` (even a patch-only one) and at least one of `to`, `patch`, `delete`; `from` never defaults to "any row". The message names the missing part.
- 수정: Add the part the message names. For a transition that should be allowed on every row write `from true`.

```aip
actor Member
resource Member { fields { id: Id; name: Text } }
resource Note {
  fields { id: Id; body: Text; owner: Member }
  rows read when owner = actor
  transition archive {
    from body != ""
    to body = ""
    allow owner = actor
  }
  expose apply archive { target id; bulk maxRows 1 }
}
```

### `DEF.DUPLICATE`

a name or key is declared twice

- 원인: Names are unique in their block: declarations, fields, transitions, aggregates, invariants, parameters. A second declaration would make the first one unreachable. A resource's transitions and extensions share one name space, because `access` and the extension list both spell them `Resource.name`: `transition approve` and `extension write approve` clash, and one of them is renamed.
- 수정: Rename or remove one of the two; the first declaration is the one the message does not point to.

### `DEF.AMBIGUOUS`

a name collides with a managed capability

- 원인: Resource names that equal a managed area of the server (for example messages or objects) would make a route mean two things.
- 수정: Rename the resource.

### `DEF.AMBIGUOUS_NAME`

a name reads as both a field and a variable

- 원인: Inside a predicate a parameter and a field of `this` may share a spelling; the checker will not choose for you. `actor` is reserved in the same way: in a condition it always means the caller row, so a field named `actor` is reachable only as `this.actor`. The same holds for an `update` effect `f = f ± term` when the transition's own row also has a field `f`.
- 수정: Rename the parameter, or qualify the field with `this.`. In an `update` effect, `f = f ± term` names the target row's field on the left, so a field of the same name on the transition's own row must be renamed.

### `DEF.UNKNOWN_TYPE`

a type that is not declared

- 원인: A field or parameter uses a type that is neither built in nor an `enum` or `resource` of this definition. Errors that depend on this field (its enum values, its policies) usually follow and disappear when it is fixed.
- 수정: Spell the type as declared: `Id`, `Uuid` (primary identity), `Text`, `Int`, `Bool`, `Json`, `Time`, `Date`, `Url`, `Email`, `Decimal(p,s)`, an `enum` or `resource` name, `X.Id`, with `?` for nullable. Declare the enum or resource if it is missing.

```aip
actor Member
resource Member { fields { id: Id; name: Text } }
enum Status { OPEN, CLOSED }
resource Ticket {
  fields { id: Id; status: Status; reporter: Member? }
}
```

### `DEF.UNKNOWN_SYMBOL`

a predicate, resource, enum value or declaration that is not declared

- 원인: The name is used but nothing with that name exists at this place. The message says what kind of thing was expected.
- 수정: Declare it, or use the spelling of the existing one (the help offers close names when there are any).

```aip
actor Member
resource Member { fields { id: Id; name: Text } }
enum Status { OPEN, CLOSED }
resource Ticket {
  fields { id: Id; status: Status }
  rows read when status = OPEN
}
```

### `DEF.UNRESOLVED_NAME`

a name that is neither a field, a variable nor an enum value

- 원인: In an expression a bare name must be a field of the row, a parameter, `actor`, `this`, `now`, `null`, or a value of the enum that the other side of the comparison has. If the type of the other side is itself unknown, this error follows from it.
- 수정: Fix an earlier DEF.UNKNOWN_TYPE or DEF.DUPLICATE first. Otherwise spell the field or enum value as declared.

### `DEF.UNKNOWN_FIELD`

a field that the resource does not have

- 원인: A select, filter, sort, policy or effect names a field the resource does not declare.
- 수정: Use a declared field (the help offers close names when there are any) or declare the field in `fields`.

```aip
actor Member
resource Member { fields { id: Id; name: Text } }
resource Note {
  fields { id: Id; body: Text; owner: Member }
  expose read { select id, body
    budget { rows 10; depth 1; deadline 2s; cost 100 } }
}
```

### `DEF.UNKNOWN_RESOURCE`

a resource that is not declared

- 원인: A traverse or reference names a resource that this definition does not declare.
- 수정: Declare the resource or spell its name as declared.

### `DEF.UNKNOWN_OPERATOR`

a filter operator that does not exist

- 원인: Filters are `field.operator`; the operators are fixed.
- 수정: Use `eq`, `in`, `isNull`, `gte`, `lte`, `gt`, `lt`, `prefix`, `contains` or `like`, whichever the field type supports (DEF.OP_TYPE_MISMATCH tells which).

### `DEF.OP_TYPE_MISMATCH`

the operator is not defined for the type of the field

- 원인: For example `gte` needs an ordered type (Time, Date, Int, Decimal), `prefix`, `contains` and `like` need Text, `isNull` needs a nullable field, and Json or reference fields cannot be sorted.
- 수정: Use an operator that fits the type, or filter by another field.

### `DEF.TYPE_MISMATCH`

the types do not fit

- 원인: Both sides of a comparison, an assignment, a predicate argument or an effect value must have the same type; conditions must be Bool. The message shows both types. An arithmetic assignment `f = f ± term` needs a non-null Int or Decimal target and a non-null term: an Int field takes an Int term, a Decimal(p,s) field takes an Int term or a Decimal term with scale <= s. A transition `input` parameter is Int or Decimal and never nullable.
- 수정: Change the value or the field so that the types are the same. A literal needs the form of its type (an enum value without quotes, a Text in quotes).

### `DEF.NULL_COMPARE_NON_NULLABLE`

a field that can never be null is compared with null

- 원인: The comparison is always false (or always true), which is almost never what was meant.
- 수정: Declare the field nullable with `?` if null is a real state, otherwise remove the comparison.

```aip
actor Member
resource Member { fields { id: Id; name: Text } }
resource Club {
  fields { id: Id; name: Text; school: Member? }
  rows read when school = null
}
```

### `DEF.BAD_VALUE`

a literal does not have the form of its type

- 원인: A Url, Email, Time, Date or Decimal literal must be written in its canonical form. A Decimal literal is a quoted string with exactly the declared scale or fewer digits (`"0.00"`, `"-12.5"`); a bare number (`0`, `0.00`) is not a Decimal literal and is rejected with this code.
- 수정: Write the literal as the message says, for example an absolute https URL, an RFC 3339 time or a quoted Decimal such as `"0.00"`.

```aip
actor Member
resource Member { fields { id: Id; name: Text } }
resource Invoice {
  fields { id: Id; owner: Member; total: Decimal(10,2); paid: Bool }
  rows read when owner = actor
  transition reset { from paid = false; to total = "0.00"; allow owner = actor }
  expose apply reset { target id; bulk maxRows 1 }
}
```

### `DEF.BAD_DEFAULT`

a field default that does not fit the field

- 원인: `default` gives a server-owned value to a create that leaves the field out. The value must fit the field exactly like an assignment written by hand: an enum variant of the field's enum, an `Int` inside its range, a `Bool`, a `Text` inside its length range, a quoted `Decimal` with the declared scale or fewer digits. `default now` needs a `Time` field; `default actor` needs a non-null reference to the `actor` resource. `default null` is never written: an omitted nullable field is already null.
- 수정: Write a literal of the field's type, use `now` on a `Time` field, or use `actor` on a non-null reference to the actor resource.

```aip
actor Member
resource Member { fields { id: Id; name: Text } }
resource Post {
  fields { id: Id; author: Member default actor; createdAt: Time default now; views: Int(0..1000) default 0; title: Text }
  rows read when true
  expose create { allow true; fields title }
}
```

### `DEF.DEFAULT_NOT_ALLOWED`

`default` is not allowed here

- 원인: A field default is declared only on a resource field, one per field, and never on `id`, on an `encrypted` field, or together with `default database` (the database owns that value). Parameters, inputs and outputs cannot carry one.
- 수정: Remove the default, or move the rule to the field that may carry it. Use `default database` only for an adopted external column.

### `DEF.BAD_DECIMAL_TYPE`

Decimal without precision and scale

- 원인: A Decimal column has an exact size; it has no default.
- 수정: Write `Decimal(p,s)`, for example `Decimal(12,2)`.

```aip
actor Member
resource Member { fields { id: Id; name: Text } }
resource Price {
  fields { id: Id; amount: Decimal(12,2) }
}
```

### `DEF.BAD_RANGE`

a range that cannot be satisfied or a value outside it

- 원인: A range such as `Text(1..100)` needs `lo <= hi`, and values assigned by a transition must lie inside the range of the field. An `Int` `input` of a transition needs a range whose lower bound is at least 1, because an arithmetic term is always positive.
- 수정: Fix the bounds or the value.

### `DEF.ID_FIELD_NEEDS_REFERENCE`

a resource field declared as `X.Id`

- 원인: A field in `resource ... fields { }` is a database column. `club: Club` is a reference: a foreign key the database checks, joinable and traversable. `club: Club.Id` would be a bare number that merely happens to be a club id, with nothing keeping it valid. The language keeps one spelling for "this row belongs to a club", so the second is rejected. The primary key follows the same rule: it is `id: Id` and nothing else, so `id: Note.Id` is rejected too. `X.Id` stays valid where no column is involved: `input`, `access` parameters, operation inputs and outputs.
- 수정: Write `club: Club` (add `?` when it may be null). Adding the reference also adds a foreign key to the table. For the key, write `id: Id`.

```aip
actor Member
resource Member { fields { id: Id; name: Text } }
resource Club {
  fields { id: Id; name: Text }
}
resource Note {
  fields { id: Id; body: Text; club: Club }
}
```

### `DEF.RESERVED_NAME`

a name the generated code cannot carry

- 원인: JavaScript reads `__proto__` as the prototype accessor, not as an ordinary key, so a resource, field, transition, operation or parameter with that name would silently vanish from generated descriptors and SDK objects, and every call that uses it would be refused.
- 수정: Rename it, for example `proto` or `protoField`.

```aip
actor Member
resource Member { fields { id: Id; name: Text } }
resource Note {
  fields { id: Id; proto: Text }
}
```

### `DEF.ARITH_NOT_ALLOWED`

arithmetic outside the one place it is allowed

- 원인: Only a transition `to` (or an `update` effect value) may change a number, written `field = field + term` or `field = field - term` with exactly one term: a positive integer literal, a positive decimal string literal, `input.name`, or a non-null numeric field of the same row (`this.g`). The term is always positive and the direction is the `+` or `-`: a negative or zero literal is refused here, and a negative or zero Decimal `input` or `this.g` value is refused at run time with `WIRE.BAD_VALUE`. Conditions never compute. PostgreSQL candidates additionally allow `field = field * term` with a positive Int term (Int or Decimal target), and `field = field / term` with a non-null Int target and positive Int term (truncation toward zero). Decimal division, second terms and COALESCE remain unsupported.
- 수정: Move the arithmetic into a transition assignment with one term, or compare with a literal.

### `DEF.ARITY_MISMATCH`

a predicate is called with the wrong number of arguments

- 원인: A predicate call passes exactly the parameters it declares.
- 수정: Pass one argument for each declared parameter, in order.

### `DEF.THIS_IN_EXISTS`

`this` used where there is no row

- 원인: `this` is the row a policy is evaluated for; inside `exists ... where` the quantified row is named instead.
- 수정: Name the row explicitly through a predicate parameter.

### `DEF.ACCESS_MISMATCH`

an access used in a place it was not declared for

- 원인: `access name = totalOfVisible(R)` guards the aggregates declared in `R` that count rows of another resource grouped by the `groupKey` field pointing back to `R`. An aggregate declared in `Task` that counts `Comment` rows per task (`groupKey task`) uses `totalOfVisible(Task)`: the argument is the resource that declares the aggregate, not the one it counts. The check fails when the argument is another resource or when the aggregate has no `groupKey`.
- 수정: Pass the resource that declares the aggregate to `totalOfVisible`, and give the aggregate the `groupKey` of the field that points to it. For an aggregate without a `groupKey`, write a guard access with a parameter instead.

### `DEF.BAD_CAPABILITY`

a capability name that is not valid

- 원인: Managed capability names are ASCII identifiers.
- 수정: Use letters, digits and `_`.

### `DEF.POLICY_CYCLE`

predicates call each other in a cycle

- 원인: A policy is expanded into one query; a cycle has no end.
- 수정: Break the cycle: move the shared part into a third predicate that calls neither.

### `DEF.POLICY_FIELD_NOT_FILTERABLE`

a field with a read policy cannot be filtered or sorted

- 원인: If a hidden value could be filtered or sorted on, the caller could infer it from which rows come back.
- 수정: Remove the field from `filter` and `sort`, or remove its `field ... read when` policy.

### `DEF.POLICY_FIELD_NOT_USABLE_IN_TRANSITION`

a field with a read policy in a transition's `from`, the value of `to`, under `repeat unchanged`, or compared with an `input` value in `allow` or an effect `when`

- 원인: A caller who cannot read the field still sees the outcome of a transition: `WIRE.INVALID_STATE` when `from` is false, `unchanged` when the row already holds the target value, and a copied value when `to` reads the field into a visible one. Each of those would reveal the hidden value, so the definition is rejected. The same holds for `f = f ± term` when `f` or the term has a read policy: an out-of-range result would answer whether the hidden value is at least some chosen size. `allow` and an effect `when` may still read a hidden field, but not in one comparison (`cmp` or `in`) together with a caller `input.*` value: the caller could vary the input and find the value at which the answer flips. A write to a hidden field without `repeat unchanged` reveals nothing, so that stays valid.
- 수정: Express the condition on a field without a read policy, or remove the field's `field ... read when` policy. For a hidden target field, drop `repeat unchanged`.

### `DEF.POLICY_FIELD_NOT_AGGREGATABLE`

a field with a read policy cannot be aggregated

- 원인: An aggregate such as `sum(field)` would reveal the hidden values.
- 수정: Aggregate another field, or remove the field policy.

### `DEF.AGG_NOT_SELECTABLE`

an aggregate that is not a per-row aggregate is selected

- 원인: Only aggregates with a `groupKey` give each row a value.
- 수정: Remove it from `select`, or give it a `groupKey` that points to this resource.

### `DEF.TRAVERSE_NOT_EXPOSED`

traversing to a resource or field that is not exposed

- 원인: A traverse can read only what the child's own `expose read` selects.
- 수정: Add the field to the child's `expose read select`, or select another field.

### `DEF.TRAVERSE_VIA_NOT_REF`

the `via` field does not reference this resource

- 원인: A one-to-many traverse follows a reference field of the child that points back.
- 수정: Name a field of the child whose type is this resource.

### `DEF.TRAVERSE_MANY_AGGREGATE`

an aggregate inside a one-to-many traverse

- 원인: Aggregates in the children of a 1:N traverse are not supported yet.
- 수정: Select a plain field, or read the aggregate on the child resource itself.

### `DEF.BAD_LIMIT`

a traverse limit outside 1..1000

- 원인: Every traverse is bounded.
- 수정: Use a number from 1 to 1000.

### `DEF.BAD_BUDGET`

a budget or bulk size outside its range

- 원인: Budgets and bulk sizes have no unlimited default: they are positive and bounded.
- 수정: Use a positive number within the product limit.

### `DEF.BAD_TARGET_ACCESS`

a target access mode outside the keyed delete contract

- 원인: `targetAccess allow` is limited to a delete transition exposed for exactly one `id` target with `bulk maxRows 1`.
- 수정: Use that exact keyed delete form, or omit `targetAccess` to retain the existing row-read policy.

### `DEF.BUDGET_DEPTH_TOO_SMALL`

a traverse needs depth 2 or more

- 원인: The root is depth 1 and each traverse adds one.
- 수정: Set `depth 2` (or more) in `budget`.

### `DEF.BUDGET_WIDENS_PRESET`

a budget override larger than its preset

- 원인: `budget Name { rows 500 }` in an `expose read` names a top-level `budget Name { .. }` preset and writes a limit over it. A preset is the ceiling a reviewer agreed to, so an override can only narrow `rows`, `depth`, `deadline`, `cost`, `offset` and `windowRows`. A larger value would widen the read without the preset changing.
- 수정: Use a value no larger than the preset's, or raise the limit in the preset itself so every read that uses it sees the change, or write the read's own inline `budget { .. }`. Switches (`cursor`, `nullableCursor`, `booleanFilter`) and an `offset` or `windowRows` the preset does not have can be added.

### `DEF.CURSOR_SORT_NOT_SELECTED`

cursor paging needs the sort fields to be selected

- 원인: A cursor is built from the sort values of the last row.
- 수정: Add the sort fields to `select`, and make sure they have no field policy.

### `DEF.CURSOR_NULLABLE_SORT`

cursor paging cannot sort on a nullable field

- 원인: Null ordering would make the page boundary ambiguous.
- 수정: Sort on a non-null field.

### `DEF.CURSOR_ID_NOT_SELECTED`

cursor paging needs `id` selected

- 원인: `id` breaks ties between rows with equal sort values.
- 수정: Add `id` to `select`.

### `DEF.GROUP_KEY_MISMATCH`

the groupKey does not reference the owning resource

- 원인: A per-row aggregate groups the source rows by the reference that points to the row it belongs to.
- 수정: Name a field of the source whose type is the owning resource.

### `DEF.ACCESS_TARGET_NOT_EXPOSED`

an extension or job `access` names a transition that is not exposed

- 원인: A write extension or a job may call only a transition that the definition exposes with `expose apply`. A transition that is not exposed, or that does not exist, is not a grantable capability. Before this code existed the same condition was reported as DEF.UNKNOWN_SYMBOL, which also means other things.
- 수정: Add `expose apply <transition> { target id; bulk maxRows N }` to the resource, or remove the `access` entry, or name a transition that is exposed.

```aip
actor Member
resource Member { fields { id: Id } }
resource Event {
  fields { id: Id; member: Member; checked: Bool }
  rows read when member = actor
  transition mark { allow member = actor; from checked = false; to checked = true }
  expose apply mark { target id; bulk maxRows 2 }
  extension write run {
    input { id: Event.Id }
    output { id: Event.Id; count: Int }
    access Event.mark
    effect db
    deadline 2s
    implementation "write.run"
  }
}
```

### `DEF.EXT_INPUT_UNBOUND`

an access input is not received by the extension

- 원인: An extension may use an access only if every input that access needs is an input of the extension with the same type.
- 수정: Add the input to the extension `input` block, with the same name and type.

### `DEF.EFFECT_MISMATCH`

the declared effect does not fit the extension kind

- 원인: A read extension has `effect none`; a write extension has `effect db`.
- 수정: Change `effect` to the value the message names.

### `DEF.UNSUPPORTED_EFFECT`

an effect that the executor cannot make atomic

- 원인: A transition cannot change the primary key of the locked row, and a many-row update needs a parent condition so that its scope is the row's own children.
- 수정: Follow the message: set only other fields, or add `parent = this.id` to the update.

### `DEF.UNSUPPORTED_INVARIANT`

an invariant condition that cannot be enforced in the database

- 원인: An invariant is a unique index; it can use the fields of the row and literals, not time, the actor or sub-queries.
- 수정: Make the condition use only fields of the row and literals.

### `DEF.MULTIPLE_ACTORS`

more than one `actor` declaration

- 원인: A definition names exactly one actor resource: the row of the caller that `actor` means in every condition. A second declaration used to replace the first silently, and every condition written for the first one then failed with unrelated field and type errors. The second declaration is now reported on its own, before those follow-on errors can arise.
- 수정: Keep one `actor Resource` line. If two kinds of callers exist, model them as one resource (for example with a role field) and write the difference in the conditions.

```aip
actor Member
resource Member { fields { id: Id; admin: Bool } rows read when id = actor }
```

### `DEF.TRAVERSE_VIA_FORM`

`traverse ... via` is not written as `Child.field`

- 원인: A one-to-many `traverse` names the child resource and the reference field in it that points back: `traverse votes via Vote.record { select id; limit 10 }`. `via record` (the field alone) and `via Vote` (the resource alone) are not accepted.
- 수정: Write `via Child.field`, where `field` is the reference field of `Child` that points to this resource.

```aip
actor Member
resource Member { fields { id: Id } rows read when true }
resource Record {
  fields { id: Id; owner: Member }
  rows read when owner = actor
  expose read {
    select id, owner
    traverse votes via Vote.record { select id; limit 10 }
    sort id
    budget { rows 10; depth 2; deadline 2s; cost 100 }
  }
}
resource Vote {
  fields { id: Id; record: Record }
  rows read when true
  expose read { select id, record; sort id; budget { rows 10; depth 1; deadline 2s; cost 100 } }
}
```

### `DEF.UNSUPPORTED`

a form that the product does not support yet

- 원인: The construct is recognised but not executable. The message says which part and what is supported instead.
- 수정: Use the supported form named in the message.

### `DEF.BAD_OPTION`

a check option has the wrong type

- 원인: The options of the development checks are a small object.
- 수정: Pass `{ "devChecks": true }` or `{ "devChecks": false }`.

### `DEF.UNKNOWN_OPTION`

a check option that does not exist

- 원인: Unknown options are rejected, not ignored.
- 수정: Use only `devChecks`.

### `DEF.ADVISORY_UNREACHABLE_READ`

an expose read that no caller can reach (advisory)

- 원인: Not an error: the definition is accepted. An `expose read` without `budget` is only a target of another resource's `traverse`; when no resource traverses it, every read of it fails at run time with WIRE.NOT_ROOT_QUERYABLE. The usual cause is a forgotten `budget`.
- 수정: Add `budget { rows N; depth 1; deadline 2s; cost N }` to the `expose read` to make it readable on its own, or traverse it from the resource that should embed it.

```aip
actor Member
resource Member { fields { id: Id; name: Text } }
resource Note {
  fields { id: Id; body: Text; owner: Member }
  expose read { select id, body
    budget { rows 10; depth 1; deadline 2s; cost 100 } }
}
```

### `DEF.ADVISORY_CREATE_DB_DEFAULT_POLICY`

create authorization depends on a database default (advisory)

- 원인: When a database-default field is omitted, its actual value may be available only after INSERT. The authorization terms independent of omitted fields are evaluated first, but the full policy can still fail after a database constraint has already been checked. This may disclose constraint conflicts before full authorization.
- 수정: Move authorization to caller-supplied values and existing authorized rows, or explicitly supply the required field under an appropriate create contract. Review the remaining disclosure risk for externally managed schemas.

### `DEF.ADVISORY_HIDDEN_UNIQUE`

a uniqueness constraint includes a policy-hidden field (advisory)

- 원인: Not an error: the definition and error contract are unchanged. An authorized write can encounter a uniqueness conflict even when the existing row or field is hidden. A uniqueness conflict can disclose existence.
- 수정: Review which callers may write the constrained values and whether the unique key should be scoped to the tenant. Do not treat a uniqueness-protected value as secret merely because its field read policy hides it.

### `DEF.ADVISORY_INT_JS_PRECISION`

an Int range exceeds the JavaScript safe integer domain (advisory)

- 원인: Not an error: PostgreSQL stores signed int64 and Python ordinary reads retain it, but TypeScript numbers cannot exactly represent every value outside ±(2^53-1). The typed decoder refuses such values rather than returning rounded integers.
- 수정: For number-based clients declare a safe Int range. Use an exact string representation if the full domain is required; a dedicated int64 wire type is not yet defined.

### `DEF.ADVISORY_ABSENCE_POLICY`

a write whose condition needs another row to be absent (advisory)

- 원인: Not an error: the definition is accepted. A transition or create whose `allow`/`from` says `not exists ...` is decided on a snapshot, so two requests that change different rows could both pass it. The server therefore runs it in a SERIALIZABLE transaction and retries a collision, which costs more than the plain path.
- 수정: If the goal is uniqueness or a capacity, declare `unique a, b` or `limit name on X = atMost N where ...` with `invariant name per field`; the database enforces those directly and cheaper. Keep the `not exists` rule when it expresses something those cannot.

### `DEF.ADVISORY_EFFECT_NO_LOWER_BOUND`

an update effect that subtracts from a field with no lower bound (advisory)

- 원인: Not an error: the definition is accepted. An `update ... { f = f - term }` effect changes a row the transition does not lock first. An Int field with a `range` is checked after the update and a result outside the range rolls everything back; a Decimal field has no range, so nothing keeps it from going below zero. Two requests that each pass their own `from` can both commit and leave the target negative.
- 수정: Declare a `check` on the target resource that reads the field, for example `check balanceNotNegative when balance >= 0`. It is enforced before commit with `WIRE.CHECK_FAILED`.

### `DEF.ADVISORY_UNUSED_PREDICATE`

a predicate that nothing uses (advisory)

- 원인: Not an error: the definition is accepted. An unused predicate is usually a rule that was meant to be applied and is not.
- 수정: Use the predicate in a `rows read`, `field ... read`, `allow` or `access`, or remove it.

### `DEF.CALLER_FILTER_POLICY_REQUIRED`

a caller-filtered aggregate does not require its source row policy

- 원인: A public count (`release count public`) and the other measures that are not covered by a row filter of their own do not hide the rows of the source resource's `rows read` policy from the caller's filter. A default `release count` applies `rows read` and is not affected. With `callerFilter read` the caller's filter is added to the aggregate's own `where`, so a caller could count the rows that match a value in a field of rows it cannot read, one value at a time. When the source has a `rows read` policy, the aggregate's `where` must therefore imply that policy: the whole policy, or one branch of a policy written as `A or B`, appears as an AND term of `where`, written the same way. Before 1.0 this was only the advisory `DEF.ADVISORY_CALLER_FILTER_POLICY` under `--dev-checks`, and only when `where` was missing.
- 수정: Repeat the source's `rows read` condition in the aggregate's `where`, alone or as an AND term (`where owner = actor and amount > 0`). When the policy is `A or B`, `where B` is enough. Or use `callerFilter none`, or drop `public` so the count applies `rows read` itself.

```aip
actor Member
access allMembers(a: Member) = true
resource Member {
  fields { id: Uuid; owner: Member; name: Text(1..100) }
  rows read when owner = actor
  aggregate nameCount: Int {
    source Member
    sourceAccess allMembers(actor)
    where owner = actor
    callerFilter read
    rowOutput none
    release count public
  }
  expose aggregate nameCount
}
```

### `DEF.ADVISORY_TENANT_UNSCOPED_READ`

a `rows read` that does not tie a tenant field to the actor (advisory)

- 원인: Not an error: the definition is accepted. AIP has no automatic tenant isolation (product/SUPPORT.md 13); the organisation boundary is a condition you write in every resource. A field is a tenant field when it has the same name and target as a reference field of the actor resource (`Task.org: Org` next to `Member.org: Org`) and some policy of the definition compares it with the actor (`rows read when org = actor.org`, or `rows read when id = actor.org` on the tenant resource): a field that no policy ties to the actor, such as a role group, is an attribute and is left alone. When the `rows read` of a resource with a tenant field neither compares that field with `actor.<field>` nor ties the row to the actor itself (`owner = actor`, `id = actor.id`), every caller reads the rows of every tenant the policy admits. Every branch of an `or` has to keep the tenant. A policy that contains `exists` and the policy `true` (see DEF.ADVISORY_PUBLIC_READ_TENANT_FIELD) are not judged here.
- 수정: Write the tenant condition into the policy: `rows read when org = actor.org and <the rest>`. When every branch of an `or` is meant to stay inside the tenant, write the condition in each branch. If the resource is shared across tenants on purpose, keep the policy and treat the advisory as read.

```aip
actor Member
resource Org {
  fields { id: Id; name: Text }
  rows read when id = actor.org
}
resource Member {
  fields { id: Id; org: Org; name: Text }
  rows read when org = actor.org
}
resource Note {
  fields { id: Id; org: Org; body: Text; published: Bool }
  rows read when published
}
```

### `DEF.ADVISORY_TENANT_UNSCOPED_COUNT`

a count that can be called on its own counts the rows of every tenant (advisory)

- 원인: Not an error: the definition is accepted and the response value is unchanged. A public count (`release count public`) does not apply the source's `rows read` policy (the public count contract); a default `release count` applies it and is not judged here. When the source resource has a tenant field (the same name and target as a reference field of the actor resource, tied to the actor by some policy of the definition, as described at DEF.ADVISORY_TENANT_UNSCOPED_READ), the source's own `rows read` keeps the tenant, and the aggregate is exposed with `expose aggregate`, a caller can read it as a standalone aggregate and the count includes the rows of other tenants whenever `where` does not tie the tenant field to the actor. A `where` that reads the caller's `input` is reported by DEF.ADVISORY_PUBLIC_COUNT_INPUT, a count without `where` by DEF.ADVISORY_PUBLIC_COUNT, and a source whose own policy forgets the tenant by DEF.ADVISORY_TENANT_UNSCOPED_READ. `sum`, `min` and `max` apply `rows read` and are not judged.
- 수정: Drop `public` so the count applies `rows read`, or add `org = actor.org` (with the field name of the source) to `where` as an AND term. If the figure is a platform-wide statistic on purpose, keep the definition and treat the number as public.

```aip
actor Member
resource Org {
  fields { id: Id; name: Text }
  rows read when id = actor.org
}
resource Member {
  fields { id: Id; org: Org; name: Text }
  rows read when org = actor.org
  aggregate openNotes: Int {
    source Note
    sourceAccess anyone(actor)
    where open = true
    callerFilter none
    rowOutput none
    release count public
  }
  expose aggregate openNotes
}
access anyone(a: Member) = true
resource Note {
  fields { id: Id; org: Org; body: Text; open: Bool }
  rows read when org = actor.org
}
```

### `DEF.ADVISORY_WRITE_WIDER_THAN_READ`

a write that can leave the caller's own view (advisory)

- 원인: Not an error: the definition is accepted. Two cases. (1) `expose create` has an `allow` that does not require every AND term of the resource's `rows read`, so a caller can create a row that the same caller then cannot read. A term is not reported when the caller does not choose what it reads (a field the database fills, or the caller alone: `actor.admin`), or when the created row is held to it anyway: a created reference must be readable, so `org = actor.org` is guaranteed when the `org` rows are limited to `actor.org`, and `video.is_deleted = false` when the `rows read` of `Video` contains it. (2) A transition that is exposed with `patch` lets the caller change the tenant field itself, and the rows of the tenant resource are not limited to `actor.<field>`, so a row can be moved to another tenant and out of the caller's view. A transition is applied to the rows the caller can read; `patch` values are not checked against `rows read` afterwards.
- 수정: Add the missing term to the `allow` (`allow org = actor.org and ...`), or limit the tenant resource's `rows read` to the caller's own tenant, or remove the tenant field from `patch`. If the caller is meant to hand rows over or to submit rows it cannot read back (an inbox), keep the definition and treat the advisory as read.

```aip
actor Member
resource Org {
  fields { id: Id; name: Text }
  rows read when true
}
resource Member {
  fields { id: Id; org: Org; name: Text }
  rows read when org = actor.org
}
resource Note {
  fields { id: Id; org: Org; body: Text }
  rows read when org = actor.org
  expose create { allow body != ""; fields org, body }
}
```

### `DEF.ADVISORY_PUBLIC_READ_TENANT_FIELD`

a `rows read when true` on rows that belong to a tenant (advisory)

- 원인: Not an error: the definition is accepted. `rows read when true` lets every caller read every row. The resource also has a tenant field (same name and target as a reference field of the actor resource, and another policy of the definition compares it with the actor, as described at DEF.ADVISORY_TENANT_UNSCOPED_READ), which usually means the rows are the data of one organisation and every organisation can read them.
- 수정: Use `rows read when org = actor.org` (with the field name of the resource). If the rows are public on purpose, such as a catalogue, keep `true` and treat the advisory as read.

```aip
actor Member
resource Org {
  fields { id: Id; name: Text }
  rows read when id = actor.org
}
resource Member {
  fields { id: Id; org: Org; name: Text }
  rows read when org = actor.org
}
resource Note {
  fields { id: Id; org: Org; body: Text }
  rows read when true
}
```

### `DEF.ADVISORY_PUBLIC_COUNT`

an explicit public count without `where` (advisory)

- 원인: Not an error: the definition is accepted. A default `release count` applies the source's `rows read` policy like `sum`, `min` and `max`, so it never reveals a hidden row. `release count public` is the explicit opt-in: it counts every row that `sourceAccess` and `where` select and does not apply `rows read`. Without `where` it also counts rows the caller cannot read, and the value changes when hidden rows are added. This advisory is reported for each such public count by every `aip service check`, with or without `--dev-checks`.
- 수정: If the broad count is intended, keep `public` and treat the number as public. Otherwise drop `public` (the count then applies `rows read`) or add the intended population to `where`. See "공개 count 계약" in spec/definition-syntax.md and product/SDK.md.

### `DEF.ADVISORY_COUNT_SOURCE_UNREADABLE`

a count over a source without `rows read` is always 0 (advisory)

- 원인: Not an error: the definition is accepted. A default `release count` applies the source's `rows read` policy, and a resource without `rows read` denies every row, so the caller can read none of the counted rows and the count is always 0. Before the fail-closed count contract such a count returned the number of rows that `sourceAccess` selects; that population is now only available as an explicit public count.
- 수정: Give the source a `rows read` policy, or write `release count public` when the whole population selected by `sourceAccess` and `where` is meant to be public.

### `DEF.ADVISORY_PUBLIC_COUNT_INPUT`

an explicit public count whose `where` reads the caller's `input` (advisory)

- 원인: Not an error: the definition is accepted and the response value is unchanged. A public count (`release count public`) does not apply the source's `rows read` policy, so a public count whose `where` compares a field with the caller's `input` (`where amount >= input.n`) counts rows the caller cannot read. The caller chooses the input, so repeated calls with different values (a binary search) reveal the distribution of a field of rows it cannot read. `sum`, `min` and `max` apply `rows read` and are not affected. Not reported when `where` already implies the source's `rows read` policy, when the source's policy is `true`, or when the `sourceAccess` guard receives every `input` that `where` reads (the guard then decides which values the caller may use; its body is not judged here). A count whose `where` has no `input` is a fixed population and gets no advisory unless `where` is missing (DEF.ADVISORY_PUBLIC_COUNT). Reported by every `aip service check`, with or without `--dev-checks`.
- 수정: If the count is meant to be public, keep it and treat the number as public. Otherwise drop `public` (a default count applies `rows read`), add the source's `rows read` condition to `where` as an AND term, pass the same `input` to the `sourceAccess` guard so it restricts the values, or release a `sum` over a 0/1 field instead.

### `DEF.ADVISORY_REPEATED_POLICY`

the same policy expression written three times or more (advisory)

- 원인: Not an error: the definition is accepted and nothing changes. A compound (`and`/`or`) condition of a `rows read`, a transition `from` or `allow`, or an `expose create allow` is written out identically in three places or more, in one resource or across resources. The order of the `and`/`or` terms and of the two sides of `=` does not matter, a policy that already calls a predicate is not counted, and a policy with `exists` is not judged. Copies drift: one of them gets the tightened rule and the others keep the old one.
- 수정: Name the condition once: `predicate live(active: Bool, banned: Bool) = active = true and banned = false`, and write `from live(active, banned)` in each place. If the copies are separate rules that only look alike today, keep them and treat the advisory as read.

```aip
actor Member
predicate live(active: Bool, banned: Bool) = active = true and banned = false
resource Member {
  fields { id: Id; active: Bool; banned: Bool }
  rows read when true
  transition close { from live(active, banned); to active = false; allow true }
  transition ban { from live(active, banned); to banned = true; allow true }
  transition mute { from live(active, banned); to active = false; allow true }
}
```
