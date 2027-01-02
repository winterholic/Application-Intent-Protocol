//! The authoring card of the product definition language: every block, the keys it accepts, what each key is for,
//! the defaults the language never assumes, and two worked definitions. It exists so that a person or an AI can write
//! one resource by reading about 13 KB (4 KB of it the two worked definitions) instead of the 24 KB syntax proposal and the V1 to V15 result documents.
//!
//! The keys come from `codes::BLOCK_KEYS`, which `tests/diagnostics.rs` keeps equal to the parser; the notes below must
//! cover exactly those keys (checked both ways). The sentences about defaults are each pinned by a test that loads a
//! definition and shows the behavior. The card is generated into `spec/definition-syntax.md`.

use crate::codes::BLOCK_KEYS;

/// `(block, key, shape, meaning)`.
pub const NOTES: &[(&str, &str, &str, &str)] = &[
    ("선언", "enum", "enum Name { A, B }", "닫힌 값 집합. 값은 따옴표 없이 쓰고 DB에는 text CHECK로 저장된다"),
    (
        "선언",
        "actor",
        "actor Resource",
        "호출자 행을 가리키는 resource. 조건식의 actor는 그 행이다. 정확히 하나이며 둘 이상이면 `DEF.MULTIPLE_ACTORS`. `actor`는 조건식에서 늘 이 변수로 풀리는 예약 이름이라, 필드나 predicate 매개변수를 `actor`라고 지으면 맨 이름 `actor`를 쓰는 조건이 `DEF.AMBIGUOUS_NAME`으로 거절된다(필드는 `this.actor`로 쓰거나 이름을 바꾼다)",
    ),
    (
        "선언",
        "predicate",
        "predicate name(p: Type, ...) = condition",
        "이름 붙인 재사용 조건. name(args)로 부르고 서로 순환 호출할 수 없다. 같은 resource의 native 정수 Id 참조끼리는 크기를 비교할 수 있으며 UUID·다른 identity namespace는 거부한다",
    ),
    (
        "선언",
        "access",
        "access name = totalOfVisible(R)  |  access name(a: Actor, c: X.Id) = condition",
        "집계·확장 결과를 누구에게 줄지 정하는 guard. guard가 막은 집계는 오류가 아니라 null을 돌려준다(행별 집계는 그 필드가 null, 단독 집계 `/read {aggregate}`는 `WIRE.ACCESS_DENIED`). 값 `0`과 구별되며 숨은 값이 없다는 뜻이 아니라 알려 주지 않는다는 뜻이다",
    ),
    ("선언", "limit", "limit name on R = atMost N where condition", "조건에 맞는 행 수의 상한. resource가 invariant로 per 필드마다 건다"),
    (
        "선언",
        "budget",
        "budget Name { rows N; depth N; deadline 2s; cost N }",
        "이름 붙인 읽기 한도(프리셋). `expose read`가 `budget Name`으로 부른다. rows·depth·deadline·cost 네 값이 모두 필요하고 `cursor` 같은 선택 키도 쓸 수 있다. 이름은 resource·predicate와 따로 센다(같은 철자도 충돌하지 않는다). 컴파일할 때 펼쳐지므로 facts와 공개 계약은 같은 값을 직접 쓴 정의와 한 글자도 다르지 않다",
    ),
    (
        "선언",
        "error",
        "error NOT_READY \"Lot is not ready to ship\"",
        "선언한 업무 거절. 이름은 대문자·숫자·밑줄로 48바이트 이하이고 문장은 200자 이하다. transition과 operation의 `require ... else NAME`이 이름으로 가리키며, 호출자는 `WIRE.RULE_REFUSED`와 `appCode`(이름), `msg`(문장)를 받는다. 선언한 정의에만 새 facts 키가 생기고 기존 정의의 facts와 지문은 그대로다",
    ),
    ("선언", "resource", "resource Name { ... }", "테이블 하나와 그 테이블을 여는 방식"),
    (
        "선언",
        "operation",
        "operation read|job|stream name { input; output; chunk; allow; effect; deadline; implementation; priority; queue; workflow { ... }; native keyed ... }",
        "resource 없는 연산. 확장 구현을 부르거나, 하나의 typed key로 제한된 native metadata projection을 실행한다. `stream`은 호출자에게 typed chunk를 SSE로 흘리고 마지막에 output 하나(또는 오류) 프레임으로 끝나는 동기 연산이다. main 후보 List·Record·Int64·Float 타입은 operation output에서만 허용(정책 입력은 미지원)",
    ),
    (
        "native keyed",
        "key",
        "key inputName = id",
        "operation 입력 하나를 source resource 기본키에 바인딩한다. key는 한 번만 선언하며 source 밖의 키는 허용하지 않는다",
    ),
    (
        "native keyed",
        "path",
        "path outputName = relation.id [when boolOutput]",
        "서버가 고른 Id/Ref 경로만 투영한다. when은 Bool predicate output이며 결과를 nullable로 제한한다",
    ),
    (
        "native keyed",
        "predicate",
        "predicate outputName = serverPredicate",
        "source row에 적용되는 Bool 서버 predicate만 투영한다. 임의 SQL·caller 식·본문·JSON·mutation은 지원하지 않는다",
    ),
    (
        "resource",
        "fields",
        "fields { id: Id; name: Text(1..100); owner: Member? }",
        "열. id: Uuid는 UUID 기본키, id: Member는 Member.id를 공유하는 1:1 기본키/외래 키다. 공유 기본키는 참조 대상의 UUID/숫자 identity와 같은 wire 형식을 쓰며 null일 수 없다. Json은 JSON 값을 읽기 위한 타입이다. 외부 schema의 기본값 필드는 타입 뒤 default database로 선언한다(읽기 nullable은 유지, create 입력은 생략 가능). 타입 뒤 `default 값`은 서버가 정하는 기본값이다: 리터럴(enum 값, 정수, true/false, 문자열, 따옴표 Decimal), `now`(Time 필드), `actor`(actor resource를 가리키는 null 불가 참조). create가 그 필드를 생략하면 서버가 `allow`를 판단하기 전에 채워서 `allow`가 최종 행을 본다. 호출자가 보낸 명시적 `null`은 생략으로 치지 않는다(null 불가 필드는 `WIRE.BAD_VALUE`). `id`·encrypted 필드·`default database`와는 함께 쓸 수 없고(`DEF.DEFAULT_NOT_ALLOWED`), 값이 필드 타입이나 범위에 안 맞으면 `DEF.BAD_DEFAULT`다. 전이의 `create` 효과가 생략한 기본값 필드도 같은 값으로 채워진다. ?는 null 허용. owner: Member는 외래 키가 있는 참조(조인·traverse 가능). fields 안에서 `X.Id`는 쓸 수 없고 오류다(DEF.ID_FIELD_NEEDS_REFERENCE). 참조 `X`를 쓴다. resource마다 한 번",
    ),
    ("resource", "rows", "rows read when condition", "호출자가 읽을 수 있는 행. 쓰지 않으면 읽을 수 있는 행이 없다"),
    (
        "resource",
        "field",
        "field name read when condition",
        "필드별 읽기 조건. 조건이 거짓인 행에서 select하면 null이고 출력 타입은 nullable이다(열이 필수여도). 이 필드는 filter·sort·집계에 쓸 수 없다",
    ),
    (
        "resource",
        "expose",
        "expose read {..} | expose apply T {..} | expose apply a, b, c {..} | expose create {..} | expose compose {..} | expose upsert {..} | expose aggregate name",
        "호출자에게 여는 것. 쓰지 않은 것은 열리지 않는다. `expose apply a, b, c { .. }`는 같은 본문을 가진 `expose apply` 여럿과 같다(모든 전이를 이름으로 적고 `*`는 없다). 없는 전이나 목록 안 중복은 각각 한 항목씩 쓴 것과 같은 오류다",
    ),
    ("resource", "aggregate", "aggregate name: Int { source R; sourceAccess a; groupKey ref; release count }", "행별 또는 단독 집계"),
    (
        "resource",
        "transition",
        "transition name { from cond; to f = v, g = w; allow cond }  |  transition name { from cond; delete; allow cond }",
        "상태 전이. from·allow는 항상 필수이고 to, patch, delete 중 하나가 필요하다. 숫자는 `f = f + 1`, `f = f - input.qty`, `f = f + this.g`처럼 자기 필드에 양의 항 하나를 적용한다. main 후보로 PostgreSQL에서 Int·Decimal에 양의 Int 곱셈, Int끼리 나눗셈(0 방향 절삭), Decimal을 양의 Int로 정확히 나누는 연산(선언 scale에서 나머지가 있으면 WIRE.BAD_VALUE 및 전체 롤백, 반올림 없음)을 허용한다. 자기 필드에서 시작하는 덧셈·뺄셈은 양의 항 2~4개까지 왼쪽부터 계산하며 각 중간 결과의 물리 숫자 범위를 검증한다. Decimal 나눗셈의 Decimal 항, 복합 곱셈·나눗셈, 오른쪽 중첩 산식은 미지원",
    ),
    (
        "transition",
        "input",
        "input { qty: Int(1..100); amount: Decimal(12,2) }",
        "호출자가 apply 요청의 `input`으로 넘기는 증감량(Int·Decimal, null 불가, 8개 이하, 선언한 키는 모두 필수). 증감 항은 항상 양수다. Int는 하한 1 이상의 range가 필수이고, Decimal은 0 이하이면 서버가 WIRE.BAD_VALUE로 거절한다. from·allow·효과 `when`(create·update·delete·notify 모두)에서 `input.qty`와 비교하되(field read 정책 필드와 같은 비교식에는 못 쓴다) `to`와 update 효과의 산술 항(기존 +·-, main 후보 *·/는 양의 Int 항만), 또는 내부 create 효과의 직접 숫자 값(`quantity = input.qty`)으로 쓴다. create의 대상 필드 타입·범위·자릿수 검사에도 맞아야 하며, 임의 표현식이나 별도의 create 권한을 열지 않는다. 서버가 잠근 행에서 계산하고 결과가 필드 범위·자릿수를 벗어나면 WIRE.BAD_VALUE로 전체 롤백한다. compose 전이로는 쓸 수 없다",
    ),
    ("resource", "unique", "unique a, b", "유일 제약"),
    (
        "transition",
        "patch",
        "patch title, content",
        "호출자의 values에서 수정할 수 있는 필드. 타입·범위는 fields와 같으며 누락은 유지, null은 nullable만. 기본키·to 대입과 중복 불가",
    ),
    (
        "transition",
        "expect",
        "expect version",
        "호출자의 expect에서 모두 제공해야 하는 이전 값. 인가 뒤 잠근 행과 NULL-safe 비교하며 불일치는 WIRE.CONFLICT. version 증감 to와 조합하면 낙관적 잠금",
    ),
    ("resource", "check", "check name when condition", "쓰기 뒤 행이 만족해야 하는 조건"),
    ("resource", "invariant", "invariant limitName per refField [deferred]", "limit을 참조 필드별로 적용한다(유일 인덱스로 집행)"),
    (
        "resource",
        "extension",
        "extension read|write|job name { input; output; access; effect; deadline; implementation; internal }",
        "표준 밖 Node·Python 확장 호출. 확장 이름은 같은 resource의 transition 이름과 한 이름 공간이다(`access`와 확장 목록이 둘 다 `Resource.이름`으로 부르므로 같은 철자는 어느 쪽인지 가릴 수 없다). `transition approve`와 `extension write approve`를 함께 선언하면 `DEF.DUPLICATE`이므로 확장을 `approveWithCheck`처럼 다르게 짓는다. `__proto__`는 `DEF.RESERVED_NAME`",
    ),
    ("resource", "docs", "docs { summary \"...\"; visibility internal }", "사람이 읽는 설명. 실행·권한에 쓰이지 않는다"),
    ("expose read", "select", "select a, b", "읽을 수 있는 필드·집계 이름"),
    (
        "expose read",
        "refIds",
        "refIds a, b",
        "select한 참조 필드 가운데 원시 외래 키 id를 대상 행의 가시성과 무관하게 공개할 것. 쓰지 않은 참조 select는 대상 resource의 `rows read`를 적용해 호출자가 대상 행을 볼 수 없으면 null이 된다(출력 타입도 nullable)",
    ),
    (
        "expose read",
        "report",
        "report category.value, occurred.month",
        "제한된 PostgreSQL opt-in 보고서 경로(고정 SHA 집중 검증 통과, 정식 지원 범위 확대 아님). 이미 노출된 비보호 필드 1~3개; value 또는 Date/Time의 UTC day/week/month. 기존 read budget과 원본 행 정책을 적용",
    ),
    (
        "expose read",
        "reportSum",
        "reportSum amount",
        "제한된 opt-in 보고서에서 노출된 Int/Decimal 단일 합계. Decimal(38, 원본 scale) 문자열; 원본 행 정책 적용. PostgreSQL만",
    ),
    (
        "expose read",
        "reportFilter",
        "reportFilter status.eq, occurred.gte, occurred.lt",
        "PostgreSQL opt-in 보고서 필터. 기존 ordinary filter에 열려 있고 select한 비보호 direct scalar field.operator만 명시할 수 있다. 호출자의 flat AND 값 조건은 원본 행 정책과 함께 집계 전에 적용된다. 관계·집계·보호 필드와 OR/트리 미지원",
    ),
    (
        "expose read",
        "relationFilter",
        "relationFilter category.title.eq, category.title.contains, category.rank.gte, category.rank.isNull",
        "제한된 PostgreSQL 루트 read 경로(실제 인증 HTTP·generated SDK 회귀 통과, 정식 지원 범위 확대 아님). 명시된 to-one traverse의 비보호 scalar 필드 eq, 숫자/날짜/시간 범위 비교, 명시적 isNull(bool), Text의 리터럴 contains/prefix(대소문자 구분, 최대 200자). 관계가 없거나 대상 행이 비가시이거나 공개 scalar가 NULL이면 동일하게 NULL로 취급한다(원시 FK 검사 아님). 대상 scalar가 non-null이어도 관계의 비가시성 때문에 isNull 선언 가능. 명시된 to-many traverse의 비보호 scalar eq는 가시 자식 중 하나라도 일치하면 부모를 선택한다(출력 limit과 독립, 기본 조건마다 별도 EXISTS; wire filter의 sameChild 배열은 한 관계의 선언된 eq 2~10개를 같은 가시 자식에 AND 적용). PostgreSQL 루트 read 전용이며 일반 중첩/all/negation 및 MySQL 관계 조건 미지원",
    ),
    (
        "expose read",
        "relationSort",
        "relationSort category.rank",
        "제한된 PostgreSQL 경로(실제 인증 HTTP·generated SDK 회귀 통과, 정식 지원 범위 확대 아님). to-one traverse의 비보호 scalar 필드 정렬. 비가시 관계는 NULL, id 동률 정렬, PostgreSQL 전용(to-many 정렬·일반 중첩·MySQL 미지원). cursor와 nullableCursor를 함께 선언하면 after의 관계 경로 키에 가시 scalar 값 또는 null을 사용한다",
    ),
    (
        "expose read",
        "window",
        "window name = rowNumber|rank|denseRank|sum f|avg f [partition a, b] order c [desc], d [rows N preceding | rows unbounded preceding]",
        "main 후보. 선언된 window 투영(PostgreSQL·MySQL 8). 정책을 통과한 행에서만 계산하고(숨은 행은 순위·누적에 영향이 없다), 분할·정렬·값 필드는 노출된 비보호 평문 필드여야 한다(분할에는 `refIds`로 원시 id를 공개한 참조도 쓸 수 있다. 공개하지 않은 참조는 대상 행이 안 보이면 null이라 묶음으로 숨은 대상이 드러나므로 `DEF.UNSUPPORTED`). 원시 SQL 없이 이름으로만 호출한다. order는 필수이며 ASC NULL 마지막, DESC NULL 처음, 같은 값은 rank·denseRank에서 같은 순위, rowNumber·sum·avg에서는 id 오름차순으로 끊는다. sum·avg에는 명시 ROWS frame(`rows N preceding`은 현재 행 포함 N+1행, `rows unbounded preceding`은 분할 시작부터 누적)이 필요하다. sum은 Decimal(38, 원본 scale), avg는 Decimal(38, 원본 scale+4)로 반올림(0에서 먼 쪽). 요청은 `{read, window: [이름], select, partition: {필드: 값}, rankAtMost: {이름: n}, limit}`이며 정렬은 첫 window의 partition, order, id 순이다. `budget windowRows`(1~100000)가 입력 행 상한이고 넘으면 `WIRE.WINDOW_INPUT_EXCEEDED`. cursor·offset·caller filter 없음",
    ),
    (
        "expose read",
        "filter",
        "filter f.op, g.op",
        "필터 허용 목록. contains는 리터럴 부분일치이며 MySQL은 column collation, PostgreSQL은 대소문자 구분 비교를 쓴다. like는 SQL LIKE 와일드카드(%·_)를 쓰며 MySQL은 column collation, PostgreSQL은 DB locale에 따른 ILIKE(대소문자 무시, 악센트·문자 폭은 구분)로 비교한다. 연산 eq in isNull gte lte gt lt prefix contains like fullText 중 필드 타입이 지원하는 것. 타입별로 쓸 수 있는 연산은 Int·Decimal·Time·Date가 eq gte lte gt lt, Text가 eq in prefix contains like, Email이 eq in, Url·Bool·Json이 eq, enum이 eq in, 참조가 eq in, Id·Uuid가 eq in gte lte gt lt이다. isNull은 위에 더해 nullable 필드에만 쓸 수 있다(Id·Uuid 제외). fullText는 main 후보로 공개된 비암호화·비보호 Text의 루트 read에서만 PostgreSQL simple 설정으로 모든 검색 토큰을 일치시킨다. 공백 검색어 금지, 최대 200자, filterTree·단독 집계·MySQL·랭킹·자동 색인 미지원. 지원하지 않는 조합은 `DEF.OP_TYPE_MISMATCH`다",
    ),
    (
        "expose read",
        "sort",
        "sort a, b",
        "정렬 허용 목록. Bool도 false < true로 정렬한다. ASC는 NULL 마지막, DESC는 NULL 처음이며 id로 동률을 정한다. nullable sort는 cursor와 nullableCursor를 함께 선언한 후보 경로에서만 사용할 수 있다. PostgreSQL에서 select에 명시된 행별 숫자 집계도 filter gte/lte/gt/lt 및 sort에 별도 선언할 수 있다. 원본 SQL 숫자 값으로 비교하고 NULL은 범위 비교에서 제외된다. 집계 sort는 cursor와 함께 쓸 수 없으며 MySQL 미지원. 집계 filter는 루트 read만 지원한다. 비용은 기존 추정치와 deadline으로 제한하며 실제 scan 상한은 아니다.",
    ),
    (
        "expose read",
        "traverse",
        "traverse rel { select a }  |  traverse name via Child.field { select a; limit N }",
        "참조를 따라 포함한다. 대상 resource의 expose select 안에서만. 1:N은 `via Child.field`로 자식 resource와 그 안의 참조 필드를 함께 쓴다(`via field`만 쓰면 `DEF.TRAVERSE_VIA_FORM`)",
    ),
    (
        "expose read",
        "budget",
        "budget { rows N; depth N; deadline 2s; cost N }  |  budget Name  |  budget Name { rows N }",
        "이 읽기를 루트로 부를 수 있게 하는 한도. 직접 쓸 때는 네 값이 모두 필요하다. `budget Name`은 같은 이름의 최상위 `budget` 프리셋을 쓰고, 뒤의 블록은 줄이기만 한다: rows·depth·deadline·cost·offset·windowRows를 프리셋보다 크게 쓰면 `DEF.BUDGET_WIDENS_PRESET`이고, cursor 같은 스위치와 프리셋에 없는 offset·windowRows는 더할 수 있다. 없는 프리셋은 `DEF.UNKNOWN_SYMBOL`",
    ),
    ("budget", "rows", "rows N", "한 번에 돌려줄 최대 행 수. 요청의 `limit`이 이보다 크면 `WIRE.ROWS_EXCEEDED`(잘라서 주지 않는다), 생략하면 이 값"),
    ("budget", "depth", "depth N", "관계 깊이. 루트가 1이고 traverse마다 1 늘어난다"),
    ("budget", "deadline", "deadline 2s", "시간 한도. ms, s, m 단위"),
    ("budget", "cost", "cost N", "추정 비용 한도"),
    ("budget", "offset", "offset N", "offset 페이징을 허용하고 그 상한을 둔다(선택)"),
    ("budget", "cursor", "cursor", "cursor 페이징을 허용한다(선택). id와 sort 필드가 select에 있어야 한다"),
    (
        "budget",
        "nullableCursor",
        "nullableCursor",
        "main 후보. cursor와 함께 선언하면 공개 nullable 정렬 필드의 null 경계를 허용한다. ASC NULL 마지막, DESC NULL 처음",
    ),
    (
        "budget",
        "windowRows",
        "windowRows N",
        "main 후보. window 호출이 읽을 수 있는 정책 통과 행의 상한(1~100000). window를 선언하면 필수이고 budget cost보다 작아야 한다",
    ),
    (
        "budget",
        "booleanFilter",
        "booleanFilter",
        "main 후보. 공개 scalar filter의 AND/OR/NOT 트리 opt-in. 기존 filter와 동시 사용 불가, depth 4, leaf 32, node 64",
    ),
    ("traverse", "select", "select a, b", "따라간 행에서 읽을 필드"),
    ("traverse", "sort", "sort a", "1:N traverse의 정렬 필드 하나"),
    ("traverse", "limit", "limit N", "1:N traverse가 돌려줄 최대 행(1~1000)"),
    ("aggregate", "input", "input { x: Type }", "호출자가 넘기는 값"),
    ("aggregate", "source", "source R", "집계할 행의 resource. 쓰지 않으면 자기 resource"),
    (
        "aggregate",
        "sourceAccess",
        "sourceAccess name  |  name(args)",
        "원본 행을 읽는 근거가 되는 access. 반드시 쓴다(원본 행 정책을 물려받지 않는다)",
    ),
    ("aggregate", "groupKey", "groupKey ref", "원본에서 이 resource를 가리키는 참조 필드. 있으면 행별 집계"),
    (
        "aggregate",
        "where",
        "where condition",
        "집계에 넣을 원본 행 조건. 기본 count는 원본 `rows read`를 적용한다. where 없는 `release count public`은 숨은 행도 세며 정의 검사가 `DEF.ADVISORY_PUBLIC_COUNT` 경고를 낸다",
    ),
    (
        "aggregate",
        "callerFilter",
        "callerFilter none | read",
        "호출자의 aggregate filter 허용 여부. 반드시 쓴다(생략하면 `DEF.MISSING_ITEM` 오류). none은 거부하고 read는 요청 필터를 허용한다. count는 source의 rows read 정책을 물려받지 않으므로, rows read 정책이 있는 source에서 callerFilter read를 쓰면 aggregate where가 그 정책을 함의해야 한다(정책 전체 또는 정책의 OR 가지 하나를 where의 AND 항으로 쓴다). 아니면 `DEF.CALLER_FILTER_POLICY_REQUIRED` 오류다(호출자가 읽을 수 없는 행의 필드 값을 필터로 확인할 수 있기 때문)",
    ),
    ("aggregate", "rowOutput", "rowOutput none", "집계가 행을 내보내는지"),
    (
        "aggregate",
        "release",
        "release count  |  release count public  |  sum(f)  |  min(f)  |  max(f)  |  avg(f)  |  countDistinct(f)  |  sumProduct(a,b)",
        "내보내는 값. sum은 Int 또는 Decimal(동일 scale, 결과 precision >= 원본, 넘으면 `WIRE.OUTPUT_INVALID`). min·max는 groupKey가 있고 입력 Int 또는 Decimal과 같은 nullable 결과 타입(빈 집합 null). avg는 Int/Decimal의 PostgreSQL numeric 평균을 선언한 `Decimal(p,s)?` scale로 반올림(groupKey 필요, 빈 집합 null, 정밀도 초과 `WIRE.OUTPUT_INVALID`, MySQL 미지원). countDistinct는 Int/Decimal/Bool/Date/Time/Id/Ref 필드의 서로 다른 non-null 값 수(Int, 빈 집합 0); Ref는 대상 행 정책도 적용. sumProduct(a,b)는 PostgreSQL Int/Decimal 두 필드의 곱을 정확한 numeric으로 합산한다. 결과는 두 scale의 합과 같은 non-null Decimal, NULL 피연산자 제외, 빈 집합 0, 정밀도 초과 OUTPUT_INVALID; MySQL 미지원.",
    ),
    (
        "extension",
        "input",
        "input { x: Type }",
        "확장이 받는 값. main 후보 `List(Text,32)`처럼 Text·Int·Bool의 최대 1~64개 배열을 선언할 수 있다. 빈 배열 가능, 원소 null 불가, 배열 자체는 ?로 nullable 선언 가능. Text 원소는 UTF-8 4096바이트 이하·NUL 금지, Int는 JS 안전 정수 범위",
    ),
    (
        "extension",
        "output",
        "output { y: Type }",
        "확장이 돌려주는 값. main 후보 List도 같은 원소·길이·null 계약을 적용한다. Record(name:Text,note?:Text?,detail:Record(active:Bool))도 main 후보로 지원한다. 이름 뒤 ?는 키 생략, 타입 뒤 ?는 null 허용, 미선언 키 거절. Record는 수준 2, 각 1~8개 필드, Text·Int·Bool 및 최대 8개 원소의 List, UTF-8 Text 4096바이트 이하. Int64는 부호 있는 64비트 정수의 정규 십진 문자열, Float는 유한 binary64 근사 JSON number(정밀한 금액은 Decimal). DB 열, 중첩 배열 및 참조 원소는 미지원",
    ),
    (
        "extension",
        "access",
        "access R.transition  |  R.aggregate  |  read.R  |  create.R  |  mongo.collection  |  redis \"key:prefix:*\"",
        "확장이 쓸 수 있는 전이·집계·Mongo 컬렉션·Redis 키. 확장이 `ctx.data`로 읽거나 만들 resource도 여기에 `read.R`·`create.R`로 적는다. 적지 않은 호출은 실행할 때 `ACCESS_NOT_DECLARED`이고, 모듈 소스에 문자열 상수로 쓴 호출은 `aip service preflight --config`가 미리 경고한다",
    ),
    ("extension", "effect", "effect none | db | managed", "read는 none, write는 db"),
    ("extension", "deadline", "deadline 2s", "실행 시간 한도"),
    ("extension", "internal", "internal", "write 확장을 서버 전용으로 표시"),
    ("extension", "implementation", "implementation \"module.function\"", "확장 모듈과 함수 이름"),
    ("operation", "input", "input { key: Resource.Id }", "호출자가 제공하는 typed operation 입력"),
    ("operation", "output", "output { id: Resource.Id; allowed: Bool }", "서버가 exact shape와 타입을 검사하는 출력 계약"),
    ("operation", "allow", "allow actor != null and policy(this)", "native keyed에서는 잠금·키 조회 SQL에 함께 들어가는 서버 정책"),
    (
        "operation",
        "chunk",
        "chunk { text: Text(0..2000) }",
        "operation stream만. 스트림 프레임 하나의 타입. 서버가 프레임마다 exact shape를 검사하고 어긋나면 스트림을 오류 프레임으로 끝낸다",
    ),
    ("operation", "maxChunks", "maxChunks 512", "operation stream만. 프레임 수 상한(1~100000, 기본 1024). 넘으면 `WIRE.STREAM_LIMIT`으로 끝난다"),
    (
        "operation",
        "maxBytes",
        "maxBytes 65536",
        "operation stream만. chunk JSON 바이트 합계 상한(1~16777216, 기본 1048576). 넘으면 `WIRE.STREAM_LIMIT`으로 끝난다",
    ),
    (
        "operation",
        "access",
        "access http.mail",
        "managed job이 쓰는 capability grant; native keyed와 함께 쓸 수 없음. stream은 `http.<name>`·`model.<name>`만 허용",
    ),
    ("operation", "effect", "effect none", "native keyed는 read/none만 허용"),
    ("operation", "deadline", "deadline 2s", "native keyed는 2초로 고정. stream은 스트림 전체 기한(최대 10분)"),
    ("operation", "implementation", "implementation \"module.function\"", "worker 실행 구현. native keyed에는 쓸 수 없음"),
    (
        "operation",
        "require",
        "require condition else NAME",
        "`allow`를 통과한 호출자에게만 선언 순서대로 평가하는 업무 전제 조건. 처음 거짓인 항목이 선언한 `error`를 `WIRE.RULE_REFUSED`로 돌려준다. `allow` 실패는 그대로 `WIRE.ACCESS_DENIED`다. `operation read|job`에만 쓰고 stream·workflow·native keyed에는 쓸 수 없다. 가려진 필드를 읽는 조건은 거절된다",
    ),
    ("operation", "internal", "internal", "server 전용 여부. native keyed에는 허용하지 않음"),
    ("operation", "native", "native keyed Resource { key; path; predicate }", "checked SQL 계획. key 하나, Id/Ref 경로와 Bool 서버 predicate만 허용"),
    (
        "operation",
        "priority",
        "priority low | normal | high",
        "worker가 실행하는 operation job의 claim 순서. 선언한 단계끼리는 엄격하게 높은 것이 먼저이고(낮은 단계는 높은 단계가 비어야 실행된다. 기한 안에 못 돌면 deadline_exceeded), 같은 단계 안에서는 principal(owner)별로 동시에 쥔 job 수가 적은 쪽이 먼저다. 선언하지 않으면 normal. job만 가능하고 read나 workflow에는 쓸 수 없다",
    ),
    (
        "operation",
        "queue",
        "queue payments",
        "worker가 실행하는 operation job이 속할 이름 있는 queue. 선언하지 않은 job은 `default` queue에 속한다. 어느 queue를 어느 instance가 몇 개까지 동시에 실행할지는 정의가 아니라 서비스 설정(`jobs.pools`)이 정한다. queue 안에서도 priority와 owner 공정 claim이 그대로 적용된다. 소문자로 시작하는 소문자·숫자·밑줄 32자 이하이고 `default`는 선언할 수 없다. job만 가능하고 read나 workflow에는 쓸 수 없다",
    ),
    (
        "operation",
        "workflow",
        "workflow { expire 3 days; failure failFast|collect; step name { ... }; result { out: source } }",
        "operation job을 서버가 소유한 그래프로 만든다. 각 step은 독립 durable job이거나 signal을 기다리는 wait다. 부모에는 worker·implementation·access·deadline이 없고(effect none) 각 job step이 자기 선언대로 실행·인가된다. job 입력에는 List(Text|Int|Bool, 1~64)도 쓸 수 있다(allow는 목록 입력을 읽지 못한다)",
    ),
    (
        "workflow",
        "expire",
        "expire 3 days  |  expire 90m",
        "인스턴스 전체 수명(1초~7 days, 기본 1 day). 지나면 남은 step을 취소하고 FAILED deadline_exceeded다. 시간 값은 90m 같은 단위 또는 `N hours`, `N days`",
    ),
    (
        "workflow",
        "failure",
        "failure failFast | collect",
        "failFast(기본)는 첫 실패·취소 때 남은 step을 취소하고 실패한다. collect는 독립 가지를 끝까지 돌리고, 실패한 step에 기대는 step은 건너뛰며, fan-out은 성공한 항목만 모으고, 실패한 항목은 `step.failures`(List<Text>, 항목 순서대로 `번호:코드`, 선언한 거절이면 `번호:WIRE.RULE_REFUSED:이름`, 밖에서 취소된 항목은 `번호:CANCELLED`)로 읽을 수 있다. 결과를 못 만들면 FAILED다",
    ),
    (
        "workflow",
        "step",
        "step name { after a, b; operation op; with { f: source }; each ...; wait ... }",
        "그래프의 한 단계. 이름은 유일하고 `after`는 앞서 선언한 step만 가리킨다(순환이 문법으로 불가능). step은 최대 32개, 인스턴스 합계 256개",
    ),
    ("workflow", "result", "result { out: source; ... }", "workflow의 output 필드마다 값 출처를 하나씩 적는다. 빠지거나 타입이 다르면 오류"),
    (
        "workflow step",
        "after",
        "after a, b",
        "이 step이 시작하려면 성공해야 하는 앞선 step. 이 step은 이들의 출력만 읽을 수 있다(전이적으로 이어진 step 포함)",
    ),
    (
        "workflow step",
        "when",
        "when input.express = true and reserve.qty >= 10",
        "조건이 참일 때만 이 step을 실행한다. 조건은 and·or·not, 비교(=, !=, >=, <=, >, <), in, null 검사(`x = null`)이며 Int·Text·Bool 값만 다룬다. 읽는 값은 workflow `input.<필드>`, 리터럴, `after`로 이어진 앞선 step의 출력뿐이다. 거짓이거나 null 값 때문에 알 수 없으면 step은 건너뛴 것으로 남고(SKIPPED, 오류 표지 `when_false`, DB 변경 없음) 그 뒤 step은 그대로 실행된다. 건너뛸 수 있는 step(`when`이 있는 step)의 출력은 다른 step의 with·each·result·when 어디서도 읽을 수 없다(`DEF.UNSUPPORTED`). 실행 중 값이 없거나 타입이 다르면 그 step이 WIRE.BAD_VALUE로 실패한다. 알 수 없는 조건 모양이 저장돼 있으면 workflow는 멈춰 서서 아무것도 시작하지 않는다. wait·each step에도 쓸 수 있고 권한·예산·step 상한은 바뀌지 않는다",
    ),
    (
        "workflow step",
        "operation",
        "operation name",
        "독립 durable job으로 실행할 다른 operation job(workflow 아님). 시작 때마다 부모 principal의 allow를 다시 평가하고 그 job의 입력 계약을 검사한다",
    ),
    (
        "workflow step",
        "each",
        "each input.urls as url max 4",
        "List 입력 하나(또는 앞선 step의 List 출력)를 원소마다 job으로 펼친다. max는 이 step이 동시에 돌리는 job 수(1~16, 인스턴스 단위 상한). 결과는 `step.field`가 원소 순서대로 모은 List이고 `step.failed`, `step.succeeded`는 Int, `failure collect`이면 `step.failures`가 실패한 원소의 `번호:코드` List다",
    ),
    (
        "workflow step",
        "with",
        "with { input: input.x; other: stepName.field; n: 7 }",
        "대상 operation의 입력을 빠짐없이 채운다. 출처는 `input.<필드>`, 앞선 `step.<필드>`, each 변수, 리터럴(\"text\", 정수, true/false)이며 타입이 호환되어야 한다. 범위·길이 제약은 실행 때 다시 검사한다",
    ),
    (
        "workflow step",
        "wait",
        "wait signalName timeout 2 days",
        "job 대신 신호를 기다리는 step. 상태는 DB에 남고 worker를 잡지 않는다. 신호가 오면 payload가 이 step의 출력이 되고 timeout 안에 안 오면 step이 실패한다(wire 코드 WIRE.DEADLINE_EXCEEDED). signal 이름은 workflow 안에서 유일",
    ),
    ("workflow step", "payload", "payload { approved: Bool }", "신호가 싣는 값의 계약(스칼라). 이 값들이 wait step의 출력이다"),
    (
        "workflow step",
        "allow",
        "allow actor != null and input.owner = actor",
        "누가 신호를 보낼 수 있는지. wait step에 반드시 쓴다(없으면 정의 오류). 신호를 보내는 호출자가 `actor`이고 workflow 입력과 payload 필드를 `input.*`로 읽는다. 거절·없는 id·모르는 workflow는 같은 WIRE.NOT_FOUND다",
    ),
    (
        "workflow step",
        "compensate",
        "compensate refundCard with { chargeId: charge.chargeId; orderId: input.orderId }",
        "이 step이 성공한 뒤 workflow가 성공하지 못하고 끝나면(실패·취소·만료) 서버가 이 보상 job을 실행한다. 성공한 step마다 선언의 역순으로 하나씩, 일반 job(재시도·멱등·effect journal 그대로)으로 돈다. 결과를 모르는(UNKNOWN) step을 만나면 운영자가 정산할 때까지 멈추고 그 뒤 step은 되돌리지 않는다. 반드시 step의 마지막 키로 쓴다. `compensate <operation>` 바로 뒤의 `with`는 보상의 입력이므로 step 자신의 `with`는 `compensate`보다 앞에 쓴다(입력이 없는 보상 뒤에 이어 써야 하면 `;`로 끝낸다). 보상 operation은 workflow가 아닌 다른 job이어야 하고 입력을 빠짐없이 채운다(입력이 없을 때만 `with` 생략). 읽을 수 있는 값은 리터럴, workflow `input.<필드>`, `after`로 이어진 앞선 step의 출력, 이 step 자신의 출력이다. `when`이 있는 앞선 step의 출력과 `step.failures`는 읽을 수 없다(`DEF.UNSUPPORTED`). 자신의 출력은 step에 `when`이 있어도 읽을 수 있다(보상은 실행된 step에만 돈다). wait·each step에는 쓸 수 없다(`DEF.UNSUPPORTED`). PostgreSQL adapter에서만 동작하며 MySQL adapter는 지원하지 않아 거절한다(preflight `FEATURE_ADAPTER_UNSUPPORTED`)",
    ),
    (
        "transition",
        "from",
        "from condition",
        "전이를 시작할 수 있는 행의 조건. 필수다(patch만 있는 전이도 마찬가지이며 `DEF.MISSING_ITEM`). 어느 행에나 허용하려면 `from true`",
    ),
    ("transition", "to", "to f = v, g = g + 1", "바뀌는 값. 대입은 쉼표로 구분한다(세미콜론은 `to`와 `from`·`allow` 같은 다른 항목 사이에만 쓴다)"),
    ("transition", "delete", "delete", "대상 행 물리 삭제. to·patch·expect·repeat unchanged와 함께 쓸 수 없다"),
    ("transition", "allow", "allow condition", "누가 부를 수 있는지"),
    (
        "transition",
        "require",
        "require condition else NAME",
        "`from`처럼 대상 행이 충족해야 하는 조건이지만 실패하면 선언한 `error`를 `WIRE.RULE_REFUSED`(appCode·msg)로 돌려준다. `allow`와 `from`을 통과한 뒤에만 선언 순서대로 평가하고 처음 거짓인 항목이 이긴다. `from` 실패는 그대로 `WIRE.INVALID_STATE`, `allow` 실패는 `WIRE.FORBIDDEN`이다. 여러 번 쓸 수 있다. 가려진 필드를 읽는 조건은 거절된다",
    ),
    ("transition", "repeat", "repeat unchanged | reject", "이미 to 상태인 행에 다시 부를 때의 처리"),
    (
        "transition effect",
        "create",
        "create R [when condition] { f = v }",
        "같은 트랜잭션에서 행을 만든다. 대상 필드가 `default`를 선언했고 효과가 생략하면 그 기본값(`now`, `actor`, 리터럴)을 쓴 것과 같다. 모든 효과(create·update·delete·notify)의 `when` 조건은 부모의 전이 전 상태와 그 전이가 선언한 `input`으로 평가하고, 거짓이면 그 효과 하나만 건너뛴다(`allow`·예산·한도·뒤 효과 실패 시 전체 롤백은 그대로). `when`은 전이 전 상태를 읽지만 create·delete·notify의 값과 대상 식은 `when` 유무와 상관없이 기존처럼 `to`를 적용한 뒤의 상태를 읽는다(`to st = DONE` 전이의 `create R when this.st = OPEN { st = this.st }`는 전이 전 st가 OPEN인 행에서만 실행되고 새 행의 st에는 DONE이 들어간다). 효과 `when`의 가려진 필드 규칙은 `allow`·update `when`과 같다: 호출자가 정한 `input`을 field read 정책 필드와 견주는 비교만 거절하고 서버 상수와의 비교는 허용한다. create·notify는 조건의 결과가 새 행이나 알림으로 보이므로 이 비교를 막는 이유가 특히 크다. MySQL 주의: MySQL 어댑터는 `input`이 있는 전이에 update가 아닌 효과(create·delete·notify)나 delete 전이가 함께 있으면 `when`을 쓰든 안 쓰든 요청 시점에 WIRE.UNSUPPORTED로 거절한다. `input`을 읽는 create·delete·notify의 `when`도 여기에 걸리며 `aip service check`와 `aip service preflight`는 이를 미리 알리지 않는다(PostgreSQL은 지원). `when`을 쓰지 않은 정의의 facts·digest는 그대로다",
    ),
    (
        "transition effect",
        "update",
        "update R [when condition] where f = v { g = w }  |  update many R maxRows N [when condition] where f = v { g = w }",
        "같은 트랜잭션에서 다른 행을 바꾼다. many는 maxRows(1~1000)와 부모 참조 조건이 필요하고, 한 효과의 전체 대상 행 수에 상한을 적용한다. 여러 부모의 대상 행을 합쳐 상한을 넘으면 WIRE.EFFECT_TARGET_MISSING으로 전체 쓰기가 취소된다. many는 대상 행이 0개일 때도 성공할 수 있다. `when` 조건은 부모의 전이 전 상태와 전이가 선언한 `input`(`when input.qty >= 10`)으로 평가하고 조건을 만족하는 부모만 효과를 실행한다. 선언하지 않은 input은 DEF.UNKNOWN_FIELD이고 호출자의 `input`을 field read 정책 필드와 같은 비교식에서 견주면 DEF.POLICY_FIELD_NOT_USABLE_IN_TRANSITION이다. 조건부 update의 값 식에 쓰는 부모의 필드도 전이 전 값을 읽는다. MySQL의 조건부 값 식은 지원되는 scalar 리터럴·직접 사전 상태 필드 및 지원되는 산술로 제한된다.",
    ),
    (
        "transition effect",
        "delete",
        "delete R [when condition] where f = v  |  delete many R maxRows N [when condition] where f = v",
        "같은 트랜잭션에서 다른 행을 물리 삭제한다. many는 maxRows(1~1000)와 부모 참조 조건이 필요하다. `when`은 create와 같은 규칙이다(거짓이면 이 삭제만 건너뜀. MySQL 제약도 create 항목과 같다)",
    ),
    ("transition effect", "notify", "notify actorRef \"topic\" [when condition]", "알림. 대상은 actor 타입 참조여야 한다. `when`은 끝에 쓰고 create와 같은 규칙이다(거짓이면 알림 행을 만들지 않음. MySQL 제약도 create 항목과 같다)"),
    ("expose apply", "target", "target id, where", "전이를 적용할 행을 id로 또는 허용한 필터로 고른다"),
    ("expose apply", "bulk", "bulk maxRows N", "한 번에 바꿀 최대 행 수. 무제한 기본값이 없다"),
    ("expose apply", "targetAccess", "targetAccess allow", "id 한 개를 고르는 delete 전이에서만 allow 정책으로 대상을 제한한다"),
    ("expose apply", "sameScope", "sameScope field", "대상 행이 모두 같은 값(예: 같은 동아리)이어야 한다"),
    ("expose apply", "internal", "internal", "공개 /apply와 묶음은 거절하고 extension·job의 access에 적은 전이만 부를 수 있다"),
    ("expose create", "allow", "allow condition", "새 행이 만족해야 하는 조건"),
    ("expose create", "fields", "fields a, b", "호출자가 값을 줄 수 있는 필드. 서버 기본값(`default`)이 있는 필수 필드는 적지 않아도 되며, 적지 않으면 호출자가 보낼 수 없고(`WIRE.FIELD_NOT_EXPOSED`) 적으면 호출자가 고르거나 생략해 기본값을 쓴다"),
    ("expose compose", "bulk", "bulk maxRows N", "최대 대상 수"),
    ("expose compose", "sameScope", "sameScope field", "대상이 같은 범위"),
    (
        "expose compose",
        "transitions",
        "transitions a, b",
        "허용하는 전이 단계. 공개 id 대상의 일반 scalar patch 전이는 targets에만 같은 비어 있지 않은 부분 values를 전달할 수 있다(PostgreSQL). input·expect·to·효과·delete와 결합하거나 self에 적용하는 patch는 지원하지 않는다.",
    ),
    ("expose compose", "selfRow", "selfRow actorRef by scopeField", "대상과 같은 범위의 요청자 자신의 행"),
    ("expose compose", "create", "create R from source, ...", "값을 서버가 읽은 행에서 가져와 만드는 행"),
    (
        "expose upsert",
        "key",
        "key a, b",
        "자연키로 만들거나 바꾸는 쓰기의 충돌 대상. 선언한 `unique`와 같은 필드를 같은 순서로 쓰고 null이 아닌 Text·Int·참조여야 하며 암호화하거나 field read 정책으로 가릴 수 없다. expose create fields에 있어야 한다. resource에는 expose create(삽입 경로 allow)가 필요하다. 요청은 `{upsert:\"R\", values:{새 행 값}, update:{values,expect,input}}`이고 응답은 `outcome`이 created 또는 updated다",
    ),
    (
        "expose upsert",
        "onConflict",
        "onConflict transition",
        "같은 key의 행이 호출자에게 보일 때 그 행에 적용하는 전이. `expose apply T { target id }`로 공개된 전이여야 하며 delete·effect가 없고 key 필드를 바꾸지 않는다. 삽입은 expose create의 allow, 갱신은 전이 자신의 policy로 각각 인가한다. 호출자에게 보이지 않는 행과 충돌하면 만들기와 같은 WIRE.ALREADY_EXISTS이고 행을 바꾸지 않는다. PostgreSQL은 관리형 저장소, MySQL은 채택한 업무 DB에서만 쓴다(SERIALIZABLE, 동시 요청은 한 쪽만 만들고 나머지는 갱신)",
    ),
    ("docs", "summary", "summary \"...\"", "한 줄 설명"),
    ("docs", "visibility", "visibility internal", "문서 노출 범위 표시"),
];

/// The notes of a block in the order of `BLOCK_KEYS`.
fn notes_of(block: &str, key: &str) -> Option<&'static (&'static str, &'static str, &'static str, &'static str)> {
    NOTES.iter().find(|(b, k, _, _)| *b == block && *k == key)
}

/// `spec/definition-syntax.md`, generated; `tests/diagnostics.rs` keeps it equal to this rendering.
pub fn render_markdown() -> String {
    let mut out = String::from(
        "# 제품 정의 언어: 작성 카드\n\n\
         > 이 문서는 `engine/aip-definition/src/syntax_card.rs`에서 생성된다. 손으로 고치지 않는다. 다시 만들려면 `AIP_UPDATE_GOLDEN=1 cargo test --locked -p aip-cli --test reference_docs`를 실행한다.\n\n\
         제품 경로(`aip service check/gen/serve`)가 읽는 정의 언어의 요약이다. PoC 언어(entity·command·query, 확장자 `.aipoc`, [grammar.md](grammar.md))와는 다른 언어이고 확장자도 다르다(`.aip`는 이 제품 정의 언어 전용이다). 정의는 `.aip` 텍스트, TS·Python 안의 `aip` 블록(`.e.ts`, `.e.py`), TS·Python 데이터 리터럴(`.h.ts`, `.h.py`) 다섯 형식 중 하나로 쓰고 모두 같은 계약이 된다. 키 목록은 파서와 같은 표에서 나오고, 오류 코드와 고치는 방법은 [definition-diagnostics.md](definition-diagnostics.md)에 있다.\n\n\
         ## 언어가 가정하지 않는 것\n\n\
         무제한 기본값과 암묵적 허용이 없다. 빠뜨리면 열리지 않거나 오류가 된다.\n\n\
         - `rows read`를 쓰지 않은 resource는 읽을 수 있는 행이 없다.\n\
         - `expose read`를 쓰지 않은 resource는 읽을 수 없다.\n\
         - `budget`이 없는 `expose read`는 루트로 읽을 수 없다. 다른 resource의 `traverse` 대상으로만 쓰인다.\n\
         - `budget`은 rows·depth·deadline·cost 네 값이 모두 있어야 한다.\n\
         - `expose apply`에는 `bulk maxRows`가 필요하다.\n\
         - `aggregate`에는 `sourceAccess`가 필요하다. 원본 행의 읽기 정책을 물려받지 않는다. `count`는 공개 count 계약을 따른다(아래 \"공개 count 계약\").\n\
         - 필드 읽기 정책(`field ... read when`)이 있는 필드는 filter·sort·집계에 쓸 수 없다.\n\
         - 필드 읽기 정책이 있는 필드는 전이의 `from`, `to`의 값 식, `repeat unchanged`가 걸린 `to` 대상에도 쓸 수 없다(`DEF.POLICY_FIELD_NOT_USABLE_IN_TRANSITION`). 결과로 가려진 값이 추론되기 때문이다. `allow`와 `repeat unchanged` 없는 `to` 쓰기는 가능하다.\n\
         - 같은 금지는 술어 호출 안(`from big(this)`, `to flag = big(this)`), `actor.*` 경로, 효과 `create`·`update`의 값과 `update`·`delete`의 대상 조건, compose `create ... from` 출처, `sameScope`에도 적용된다. 호출자가 정하는 값(`input`, 쓰기 요청의 새 행 값, `patch`로 쓰는 필드)을 가려진 필드와 한 조건에서 견주는 것도 `allow`, 효과 `when`, `expose create`의 `allow`, `check`, operation `allow`, 집계 `where`와 `sourceAccess` guard에서 막는다(성공·거절의 경계로 가려진 값이 이분 탐색되기 때문). 호출자가 고르지 않은 서버 상수와의 한 비트 비교는 `allow`·`when`에서 허용한다.\n\
         - `unique`·`limit`·`invariant` 위반(`WIRE.ALREADY_EXISTS`, `WIRE.INVARIANT_VIOLATED`)은 호출자가 볼 수 없는 행과 충돌해도 같은 코드로 실패한다. 존재는 알려도 오류 본문에 그 행의 id나 값은 싣지 않는다.\n\
         - `fields` 안에서 다른 resource를 가리키는 타입은 참조 `X` 하나뿐이다(외래 키가 생긴다). `X.Id`는 `input`·`access` 인자·operation 입출력처럼 DB 열이 아닌 자리에서만 쓰며, `fields` 안에서는 정의 오류(`DEF.ID_FIELD_NEEDS_REFERENCE`)다. 기본 키는 숫자 `id: Id`(기본) 또는 UUID `id: Uuid`로 선언하며 `id: Item.Id`는 같은 오류다.\n\
         - 다른 행이 없음에 의존하는 `allow`·`from`(`not exists`, predicate 안과 중첩 포함)이나 그런 `check`가 걸린 전이·create는 서버가 SERIALIZABLE 트랜잭션으로 실행하고, 직렬화 실패·교착은 같은 요청을 서버가 최대 3회 다시 실행한다. 유일성·정원이 목적이면 `unique`나 `limit`과 `invariant`가 더 싸다.\n\
         - 알 수 없는 키는 무시하지 않고 오류다.\n\
         - 문법 오류는 첫 번째에서 멈춘다. 의미 오류는 모아서 보고하며 원인을 먼저 둔다.\n\
         - 파일 맨 앞의 UTF-8 BOM(U+FEFF) 하나는 파일 표지로 보고 무시한다(다섯 형식 모두). 둘째 BOM이나 파일 안의 BOM은 `.aip`에서 낯선 문자 오류다.\n",
    );
    out.push_str("\n## 블록과 키\n");
    for (block, keys) in BLOCK_KEYS {
        out.push_str(&format!("\n### {block}\n\n| 키 | 형태 | 뜻 |\n|---|---|---|\n"));
        for key in *keys {
            let (shape, meaning) = notes_of(block, key).map_or(("", ""), |(_, _, s, m)| (*s, *m));
            out.push_str(&format!("| `{key}` | `{}` | {meaning} |\n", shape.replace('|', "\\|")));
            if block == &"transition effect" && key == &"update" {
                // `latest` is an update value/target expression, not another effect/block key.
                out.push_str("| `latest` | `latest R row where condition order by row.created select row.field [otherwise fallback]` | update 값 또는 대상 일치 조건에서 서버가 고른 최신 행의 필드를 사용한다. 대상 조건은 선택 행이 없으면 일치하지 않아 단일 대상 효과가 전체 전이를 거부하며, 필수 필드 대입의 NULL 제한은 그대로다. 선택 부재까지 보호하도록 SERIALIZABLE을 요구한다. 정렬은 Int·Decimal·날짜/시각·참조 필드만 허용하며 NULL 마지막·내림차순이고 동률은 id 내림차순이다. 행이 없으면 NULL 또는 같은 타입의 `otherwise`를 쓰며, 선택한 행의 필드가 NULL이면 그 NULL을 보존한다. 갱신 대상 resource를 다시 조회할 수 없고 field-read로 가린 값도 사용할 수 없다 |\n");
            }
        }
        if block == &"expose upsert" {
            // This input-shape rule is independent of which upsert branch is taken.
            out.push_str("\n충돌 전이의 입력 계약은 삽입 여부를 결정하기 전에 검사한다. 따라서 아직 행이 없어 생성되는 첫 호출에서도 선언된 `input`과 `expect`의 모든 키가 필요하며, `patch`가 있으면 `update.values`에 선언된 필드를 하나 이상 넣어야 한다. 선언하지 않은 입력 객체는 보내지 않는다. 세 가지 모두 선언하지 않은 전이의 경우에만 `update` 전체를 생략할 수 있다. 이 검사는 기존 생성/갱신 인가를 대체하지 않는다.\n");
        }
    }
    out.push_str(
        "\n## 공개 count 계약\n\n\
         `release count`는 `sum`·`min`·`max`처럼 원본의 `rows read`를 적용해 호출자가 읽을 수 있는 행만 센다(fail-closed 기본). 숨은 행이 늘어도 값은 바뀌지 않는다. `sourceAccess`와 `where`가 고른 모든 행(숨은 행 포함)을 세는 공개 count는 `release count public`으로 명시해야 한다.\n\n\
         - 공개 count의 위험: `where`가 없으면 호출자가 읽을 수 없는 행도 센다. 숨은 행이 늘면 값이 바뀐다. 정의 검사가 `DEF.ADVISORY_PUBLIC_COUNT`(where에 호출자의 `input`을 쓰면 `DEF.ADVISORY_PUBLIC_COUNT_INPUT`) 경고를 낸다(`--dev-checks` 없이도, 오류 아님).\n\
         - 필터 오라클: 공개 count가 `callerFilter read`이고 원본에 `rows read`가 있으면 호출자 filter로 숨은 행의 필드 값을 한 값씩 셀 수 있다. 그래서 `where`가 원본의 `rows read` 정책을 함의해야 하고, 아니면 `DEF.CALLER_FILTER_POLICY_REQUIRED` 오류다. 기본 count는 `rows read`를 직접 걸어 세므로 해당하지 않는다. 함의는 정규화된 식의 구조로만 본다. `where`의 AND 항에 정책 전체가 있거나(`where owner = actor and amount > 0`), 정책이 `A or B`일 때 한 가지(`B`)가 있으면 통과한다.\n\
         - 원본에 `rows read`가 없으면 기본 count는 항상 0이다(`DEF.ADVISORY_COUNT_SOURCE_UNREADABLE`). 모집단 전체가 의도면 `release count public`을 쓴다.\n\
         - 호환 영향: 기존 정의가 `release count`로 숨은 행까지 세던 값은 이제 호출자가 읽을 수 있는 행 수다. 값을 유지하려면 `release count public`으로 바꾼다. 공개 count만 facts에 `countScope: \"public\"`을 더하므로 기본 count의 facts와 digest는 바뀌지 않는다. 자세한 내용은 `product/SDK.md`의 \"공개 count 계약\"에 있다.\n",
    );
    out.push_str(
        "\n## 타입 범위\n\n\
         `Int(lo..hi)`의 양 끝은 포함되며 음수 경계도 쓸 수 있다(예: `Int(-1000..1000)`, `Int(-1000..-1)`). \
         범위는 `lo <= hi`여야 한다. 부호는 Int 범위에서만 허용하며 Text 길이·budget·Decimal 자릿수에는 허용하지 않는다. \
         기존 정수 토큰의 크기 한도는 유지한다. operation 입출력 범위는 음수도 JavaScript 안전 정수 영역 안이어야 한다. \
         이 구문은 범위 선언이며 식의 음수 리터럴 문법을 추가하지 않는다.\n\n\
         `Decimal(p,s)` 값은 따옴표 문자열 리터럴로 쓴다: `to total = \"0.00\"`, `price >= \"1.50\"`. 소수 자릿수는 `s` 이하, 정수부는 `p-s`자리 이하이고 앞자리 0(`01`)과 `+` 부호는 없다. 숫자 그대로 쓴 `0`이나 `0.00`은 Decimal 리터럴이 아니며 `DEF.BAD_VALUE`로 거부된다.\n",
    );
    // Four host declarations of the same independent, small public collection catalog.
    // The diagnostic suite parses the rendered code fences and compares their execution and metadata.
    const DECLARATION: &str = "actor Archivist\nresource Archivist { fields { id: Id } }\nresource Collection {\n  fields { id: Id; title: Text(1..80) }\n  rows read when true\n  expose read { select id, title; sort id; budget { rows 10; depth 1; deadline 1s; cost 50 } }\n}\n";
    const DATA: &str = r#"{
  "actor": "Archivist",
  "resources": {
    "Archivist": { "fields": { "id": "Id" } },
    "Collection": {
      "fields": { "id": "Id", "title": "Text(1..80)" },
      "rows": "true",
      "read": {
        "select": ["id", "title"], "sort": ["id"],
        "budget": { "rows": 10, "depth": 1, "deadline": "1s", "cost": 50 }
      }
    }
  }
}"#;
    out.push_str("\n## 호스트 형식의 최소 선언\n\n동일한 작은 소장품 카탈로그를 네 호스트 형식으로 쓰는 예다. 코드 실행 없이 선언을 읽는다. [개발 작업 흐름](../product/DEVELOPER-WORKFLOW.md)의 형식 표도 참고할 수 있다.\n");
    out.push_str(&format!("\n### `.e.ts`\n\n```ts\nimport {{ aip }} from \"@aip/define\";\nexport const app = aip`\n{DECLARATION}`;\n```\n"));
    out.push_str(&format!("\n### `.e.py`\n\n```python\nfrom aip.define import aip\ndefinition = aip(\"\"\"\n{DECLARATION}\"\"\")\n```\n"));
    out.push_str(&format!("\n### `.h.ts`\n\n```ts\nimport {{ define }} from \"@aip/define\";\nexport const app = define({DATA});\n```\n"));
    out.push_str(&format!("\n### `.h.py`\n\n```python\nfrom aip.define import define\ndefinition = define({DATA})\n```\n"));
    out.push_str("\n## 작성 예 1: 읽기, 정책, 집계, 관계\n\n```aip\n");
    out.push_str(include_str!("../examples/sensor-network.aip"));
    out.push_str("```\n\n## 작성 예 2: 쓰기, 연산, 확장\n\n```aip\n");
    out.push_str(include_str!("../examples/equipment-maintenance.aip"));
    out.push_str("```\n");
    out
}
