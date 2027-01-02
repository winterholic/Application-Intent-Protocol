# CL-IDP: 여러 IdP, 경로별 credential 정책, 운영자 연결 (AUTH-05, D-1·D-2·D-3 A)

2027-01-02. 작업 브랜치 `cl-idp`(기준 `origin/main` 74601e4d). 창시자 결정 D-1 A, D-2 A, D-3 A를 구현했다. 체크리스트 상태는 바꾸지 않았다. 출처: `NEXT-AREAS-founder-decisions-2027-01-02.md`, `CL-AUTHNET-idp-equivalence-2027-01-02.md`.

## 커밋

| 커밋 | 내용 |
|---|---|
| 53465b29 | D-1: `auth.issuers[]`, `accounts.issuer`, `principal bind|revoke --issuer`, `api-key issue --issuer` |
| acabb558 | D-2: `auth.route_policies`, `Session.credential`, 전 ingress 적용 |
| a4805ddc | D-3: 명시적 운영자 연결 시험, 삭제(erase) 한계 문서 |
| dcd3d73c | 이 증거 파일 |
| (다음 커밋) | 독립 검토 지적 F1~F8 수정 (아래 "검토 지적 수정") |

(위 네 SHA는 `origin/main` 8f3e4d75로 rebase한 뒤의 값이다.)

## 정한 것(권고안 선택, 질문하지 않음)

D-1
- `auth.issuers[]` 항목: `name`(`[a-z0-9_-]` 1~32자, 항목끼리 유일, `default`=`auth.issuer`의 이름이므로 예약, `accounts_session|accounts_cookie|api_key` 예약), `issuer`(`auth.issuer`와 같은 형식, 모든 발급자 사이에서 유일), `audience`(문자열 또는 8개 이하 배열), `jwks`(file|https), `clock_skew_secs`(0~300, 기본 0). 최대 16개. 기존 단일 `auth`는 그대로다.
- 추가 발급자에는 `provisioning`을 두지 않았다. 자동 생성은 `auth.issuer`에만 적용하고 추가 발급자는 운영자가 `bind`한 principal만 해석한다(범위 밖으로 남김).
- 라우팅: 서명 검증 전에 `iss`만 읽어 어느 발급자의 키 집합·audience·시계 여유를 쓸지 고른다. 고른 발급자가 서명, `iss`, `aud`, 수명을 다시 전부 강제한다. 모르는 `iss`는 기본 발급자 검증기로 가서 단일 발급자와 같은 오류가 난다. 키 집합·캐시·갱신 잠금은 발급자별이다(한 IdP 장애가 다른 IdP를 막지 않음). 시계 여유는 `iat`·`nbf`의 아래쪽만 움직이고 `exp`와 900초 수명 상한은 늘리지 않는다. 시작할 때 모든 발급자의 키 집합을 읽고 하나라도 못 읽으면 시작하지 않는다.
- principal은 원래부터 `(issuer, subject)`였다(`aip_principals` PK). `principal bind|revoke --issuer`는 이름(`default` 포함) 또는 설정된 발급자의 정확한 URL이다. `auth.issuers`가 없을 때만 생략이 `auth.issuer`이고, 있으면 생략을 `BAD_PRINCIPAL`로 거부한다(검토 F7). 모르는 값도 `BAD_PRINCIPAL`.
- `accounts.issuer`(선택, 생략하면 이전 동작 그대로이고 8b8e06b0의 계정 id 충돌 검사도 그대로): 설정하면 내장 토큰·세션·API key·계정 principal이 그 값의 공간을 쓴다. 토큰 모드에서는 `auth.issuers` 항목 정확히 하나의 `issuer`와 같아야 하고(그 항목의 jwks가 `accounts.kid` 공개 키를 가진다), 쿠키 모드에서는 어떤 항목과도 같으면 안 되는 이름공간이다. `auth.issuer`와 달라야 한다. 이 모드에서 외부 토큰은 구조상 계정 principal에 닿지 못하고, `accounts.issuer`를 주장하지만 `accounts.kid`로 서명하지 않은 토큰은 `auth.principal_unbound`로 거부한다. "내장 토큰인가"는 `kid` 단독이 아니라 `kid`와 `iss`가 모두 맞는가다(다른 발급자의 키 집합에 같은 `kid`가 있어도 내장 토큰이 아니다).
- `principal bind|revoke`는 분리된 `accounts.issuer` 공간을 거부한다(`accounts` 명령이 관리). `api-key issue`는 `--issuer`가 없으면 계정의 발급자, 있으면 그 발급자의 principal에 key를 묶는다. API key 검증은 key의 발급자가 계정 발급자이거나 검증기가 아는 발급자이면 받는다. `api-key rotate`는 옛 key의 발급자를 유지한다.
- 상대 경로 `auth.issuers[].jwks.path`는 설정 파일 기준으로 풀린다(`auth.jwks`와 같음). 시험이 처음 실패해서 발견한 빈틈이고 고쳤다.

D-2
- 키 모양은 `rate_policies` 선례를 따른다: `auth.route_policies: [{name, routes, actions?, credentials?, anonymous?}]`. `routes`는 `rate_policies`와 같은 route class 이름, `actions`는 `rate_policies`와 같은 철자에 `/jobs/enqueue`의 operation 이름을 더한다. `credentials`는 발급자 이름(`default` 포함), `accounts_session`, `accounts_cookie`, `api_key`. 생략하면 모든 종류(인증만 요구). `anonymous`의 기본은 `false`, `credentials` 없이 `anonymous: true`는 아무것도 좁히지 못하므로 시작할 때 거부한다.
- 좁히기만 한다. 정책이 없는 route는 그대로이고, 정책이 허용한 credential도 같은 principal·같은 정책 규칙을 거친다. 한 요청에 여러 정책이 걸리면 모두 허용해야 한다(AND). 원자 묶음은 단계 하나가 걸리면 전체에 적용한다.
- credential 종류는 `Session.credential: Option<String>`. 검증기가 발급자 이름으로 채우고, 내장 계정이 자기 토큰(`accounts_session`), 쿠키와 `aips_` 베어러(`accounts_cookie`), API key(`api_key`)로 덮어쓴다. 값이 없으면(`None`) 종류를 나열한 정책에서 거부(fail closed).
- 거절은 기존 `WIRE.UNAUTHENTICATED` 하나다. 익명과 잘못된 종류가 같은 본문이고 어떤 종류가 허용되는지 알리지 않는다. 로그의 `cause`는 `auth.credential_not_allowed`이고 `developer_diagnostics`에서만 본문에 붙는다. 정책 거절은 세션 쿠키를 지우지 않는다(세션은 유효하다). 토큰 검증 실패는 정책보다 먼저 거절된다.
- 시작할 때 모르는 route class, 형식 오류, 중복 이름, 이 설정에서 존재할 수 없는 종류를 `AUTH_CONFIG`로 거부한다(preflight도 같은 문구). 내장 계정 토큰만 검증하는 `auth.issuers` 항목은 발급자 이름으로 나열할 수 없다(그 토큰은 `accounts_session`).
- 적용 지점: 라우트 단계는 `enforce_admission` 안에서 한 번(정적 mount, 원시 object, 본 경로 전부가 이 함수를 이미 지난다), action 단계는 본 경로에서 SEC-12 action admission 앞에서 한 번, 브라우저 WebSocket 첫 프레임은 `realtime::admit_browser_session`, 열린 연결 재확인은 `same_write_principal`이 credential 종류를 비교한다.

D-3
- 새 장치는 없다. D-1의 `principal bind --issuer`로 발급자마다 같은 `--actor`에 묶으면 되고, 서비스는 이메일·`sub`로 자동 병합하지 않는다. `privacy erase`는 actor 하나를 닫고 그 actor에 묶인 principal 전부(발급자 무관, `WHERE actor_id`)를 폐기한다(engine/aip-transport/src/privacy.rs `disable_principals`). 연결하지 않은 다른 actor, 닫힌 뒤 새로 묶은 principal, IdP 쪽 계정은 범위 밖이다. `product/ACCOUNTS.md`와 `product/OPERATIONS.md`에 한계로 적었다.

## 시험 행렬 (실제 `aip service serve` + 실제 PostgreSQL 17, 로컬에서 만든 RSA 키)

### 발급자 라우팅 (세 키 집합이 모두 kid `k1`)
| 토큰 | 결과 |
|---|---|
| 정상 primary / staff(두 audience 모두) / partner | 각자의 principal, 각자의 actor와 행 |
| 같은 `sub`(alice)를 primary와 staff가 | 서로 다른 principal(actor 101, 102) |
| staff 키로 `iss`=primary | `WIRE.UNAUTHENTICATED` |
| primary 키로 `iss`=staff | `WIRE.UNAUTHENTICATED` |
| partner 키로 `iss`=staff | `WIRE.UNAUTHENTICATED` |
| 모르는 `iss` | `WIRE.UNAUTHENTICATED` |
| staff 키, 모르는 kid | `WIRE.UNAUTHENTICATED` |
| 발급자 시계 여유(staff 30초, 20초 미래 `iat`) | staff 허용, primary(0초) 거절 |
| `principal revoke --issuer staff` | staff alice만 거절, primary alice 정상 |

### 분리된 `accounts.issuer`(토큰 모드)에서 외부 토큰 대 계정 principal
sub = 계정 id 인 토큰: primary, staff, partner, `sid`를 실은 primary 토큰, 계정 발급자를 주장하는 rogue 키(`sid` 유무 둘 다) 여섯 경우 모두 `/read`·`/session`이 `WIRE.UNAUTHENTICATED`이고 계정은 영향이 없다. 같은 값을 운영자가 staff 발급자로 `bind`하면 그것은 staff의 principal이고 계정과 별개다. 쿠키 모드(이름공간만)와 `accounts.issuer` 생략(공유, 충돌 검사 유지, 다른 발급자 키가 `accounts.kid`를 달고 와도 내장 세션이 아님)도 시험한다.

### 경로 정책 허용·거절 행렬
정책: `secret-read`(read, action `Secret`: staff·accounts_session), `writes`(write: default·api_key), `gate`(operation·managed, action `gate`: staff). 모든 principal이 `staff` 역할 actor라서 거절은 정책 때문이다. "정책 거절"은 `200 WIRE.UNAUTHENTICATED`.

| credential | read Note(정책 없음) | read Secret | close 자기 Note | REST create | enqueue gate |
|---|---|---|---|---|---|
| 익명 | ok(행 없음) | 정책 거절 | 정책 거절 | 정책 거절 | 정책 거절 |
| default(primary IdP) | ok | 정책 거절 | ok | ok | 정책 거절 |
| staff(`auth.issuers`) | ok | ok | 정책 거절 | 정책 거절 | ok |
| partner | ok | 정책 거절 | 정책 거절 | 정책 거절 | 정책 거절 |
| accounts_session | ok | ok | 정책 거절 | 정책 거절 | 정책 거절 |
| api_key(내장 계정 key) | ok | 정책 거절 | ok | ok | 정책 거절 |
| api_key(staff 발급자 principal의 key) | ok | 정책 거절 | ok | ok | 정책 거절 |

추가로 확인한 것: 거절된 쓰기는 아무것도 바꾸지 않는다(`done=false`, REST create 0행). 거절 본문에 `cause`·`detail`이 없고 익명과 잘못된 종류의 본문이 같다(requestId 제외). 정책이 허용한 primary 사용자가 남의 Note를 close하면 제품 규칙이 거절한다(정책이 아니다). 정책이 허용한 staff 발급자 토큰이라도 역할이 없는 actor는 제품이 거절한다. 정책이 없는 `/session`은 모든 종류가 통과한다. 쿠키 모드: `accounts_cookie`와 `aips_` 베어러만 쓰기 허용, api key·primary·partner 토큰은 정책 거절, 정책 거절 응답에 `set-cookie` 없음. `anonymous: true`+목록, 목록 없는 정책(인증만 요구), 양립 불가능한 두 정책(아무도 통과 못 함), 안 걸린 route, 나쁜 토큰은 `anonymous: true`여도 정책 이전에 거절.

### 한 정책을 모든 route class에 건 ingress 범위 (staff 허용, partner·익명 거절)
`/read`, `/apply`, `/status`, `/session`, `/capabilities`, `/extension`, `/operation`, `/operation/stream`, `/jobs/enqueue`, `/jobs/cancel`, `/events/read`, `/events/head`, `/files/put`, `/objects/sign`, `/messages/enqueue`, `/rag/search`, `/events/subscribe`(SSE 열기) 17개 경로에서 partner·익명은 모두 `WIRE.UNAUTHENTICATED`, staff는 각 경로 자체의 답(`BAD_REQUEST`, `NOT_EXPOSED`, `NOT_AVAILABLE`, `/session`은 ok)이고 정책 거절이 아니다.

## 실행한 명령과 결과 (전부 `CARGO_TARGET_DIR=/Volumes/Backup/projects/aip/cl/target-authnet`, `-j 2`, 자체 PG17 포트 55841)

| 명령 | 결과 |
|---|---|
| `cargo test -p aip-cli --test idp_multi_issuer_http` | 13 passed (검토 지적 시험 4개 추가) |
| `cargo test -p aip-cli --test pg_accounts_http` | 23 passed |
| `cargo test -p aip-cli --test auth_equivalence_http` | 5 passed |
| `cargo test -p aip-cli --test preflight` | 15 passed (새 시험 `idp_and_route_policy_settings_are_refused_by_preflight_and_serve_alike` 포함, 무효 사례 6개 추가) |
| `cargo test -p aip-cli --test help_commands` / `--test codes` / `--test error_codes` | 3 passed / 11 passed / 6 passed |
| `cargo test -p aip-auth --tests` | lib 37, 통합 2·11·7(`multi_issuer` 7) passed |
| `cargo test -p aip-service --lib` | 190 passed (`idp_config` 9, `documentation_matches_registry` 포함) |
| `cargo test -p aip-migrate --lib` | 25 passed, 1 ignored(기존) |
| `cd engine/aip-transport && cargo test --lib` (spike-v6-transport, `wire_codes` 모듈 포함) | 269 passed (`route_policy` 9) |
| `AIP_BIN=$CARGO_TARGET_DIR/debug/aip node --test product/tests/sdk-accounts-service.test.mjs` | 9 passed |
| `cargo check -p aip-service -p aip-cli --features aip-cli/mysql --lib --bins`, `cargo check -p aip-cli --features aip-cli/mysql --tests` | Finished (MySQL 컴파일 확인만). `-p aip-service --tests`는 main의 `job_unknown_guarantee_cli.rs`가 `Effects::lookup` 필드 없이 초기화돼 컴파일되지 않는다(13e787f4 이후 main 전체의 문제이며 이 브랜치가 건드린 파일이 아님) |
| `cargo clippy -p aip-auth -p aip-service -p aip-cli --tests`, `cd engine/aip-transport && cargo clippy --lib` | 내가 고친 파일에 경고 없음(기존 파일의 `unwrap` 경고는 그대로) |
| `rustfmt --check`(루트 `rustfmt.toml`)와 `cargo fmt --manifest-path engine/aip-transport/Cargo.toml --check` | 내가 고친 파일 모두 통과(`rest_openapi.rs:78`의 기존 차이만 남음) |

`error_codes`는 main 8f3e4d75의 수정으로 통과한다(6 passed). 새 오류 코드는 만들지 않았다.

## 실행하지 않은 것 (NOT_RUN)

- 실제 MySQL/MariaDB: 다중 발급자 검증은 MySQL과 공유하는 검증기라서 구현되고 `principal --issuer`와 `Session.credential` 설정도 MySQL 경로에 넣었다. 컴파일만 확인했고 실제 MySQL로는 돌리지 않았다. 내장 `accounts`는 MySQL에서 원래 거절된다(`ACCOUNTS_UNSUPPORTED`).
- 실제 IdP(Keycloak, Okta, Entra 등) 두 realm 시험(A5): 실행하지 않았다. 모든 시험은 로컬 RSA 키와 파일 JWKS를 쓴다. https JWKS를 발급자마다 쓰는 경로는 단위 수준 코드 경로(`KeySource`)만 공유하며 두 발급자 https 종단 시험은 하지 않았다.
- 브라우저 WebSocket 첫 프레임의 정책 검사(`realtime::admit_browser_session`)는 라이브 시험이 없다. SSE 열기와 본 경로는 시험했다. 코드 변경은 한 곳이고 같은 `allows_route`를 쓴다.
- 정적 mount와 원시 object 전송에서 정책 거절은 라이브로 시험하지 않았다(같은 `enforce_admission`을 지나는 것을 코드로 확인). `/objects/sign`(본 경로)은 시험했다.
- `privacy erase` 종단 시험(연결된 여러 principal이 함께 폐기되는지)은 하지 않았다. 동작은 코드(`disable_principals`의 `WHERE actor_id`)로 확인했다.
- 컨테이너 런타임, 운영 DB, 배포, 태그, 공개는 하지 않았다.

## 남은 틈과 결정

- 정책은 자기가 적은 route class에만 걸린다. `/read`의 action 정책은 쿼리를 쓰는 `realtime` 구독을 덮지 않는다(`realtime` route에 정책을 걸어야 함). 문서에 적었다.
- 이미 큐에 들어간 job은 실행할 때 정책을 다시 보지 않는다(grant에 credential 종류가 없다).
- 추가 발급자에는 자동 provisioning이 없다. 필요하면 별도 결정(`provisioning`을 발급자별로 둘지).
- 이미 계정이 있는 배포에 `accounts.issuer`를 나중에 켜면 기존 계정 principal이 새 공간에서 안 보인다. 이전 명령은 만들지 않았다(확인 필요: 이전 절차가 필요한지).
- `accounts`와 `auth.issuers`를 함께 쓰면서 `accounts.issuer`를 생략한 설정에 대한 시작 경고는 넣지 않았다(미변경 설정의 출력을 바꾸지 않으려는 선택).
- 정책 거절이 `WIRE.UNAUTHENTICATED`라서 토큰 모드 SDK가 재발급을 한 번 시도할 수 있다(SDK의 기존 401 처리). 정책 거절에 별도 코드를 쓸지는 결정 사항이다. 이번에는 "기존 코드 사용, 종류 노출 금지"를 따랐다.
- `origin/main`이 그동안 앞으로 갔고(Dot의 커밋) 이 브랜치는 rebase하지 않았다. 핫 파일 변경은 `crates/aip-service/src/lib.rs`(Principal 서브커맨드·`anchor_paths` 한 줄·serve 한 줄), `engine/aip-transport/src/lib.rs`(`enforce_admission` 앞 분기, 새 `enforce_route_policy`, 본 경로의 action 단계 블록 하나, `same_write_principal` 한 줄, `request_actions`의 가시성)로 작게 유지했다.

## 검토 지적 수정 (독립 검토 F1~F8)

| 지적 | 고른 것 | 시험 |
|---|---|---|
| F1 `/operation/stream`이 action 없이 통과 | `route_policy::actions_of`가 `/operation/stream`도 `body.operation`을 센다(`/jobs/enqueue`와 같다). route class는 `operation` 그대로 | `an_action_policy_is_not_bypassed_by_streams_composes_aggregates_or_the_session_route`: partner·익명은 정책 거절, staff는 정책이 막지 않음 |
| F2 compose·집계 | compose는 `Res.$compose`에 더해 단계마다 `Res.<전이>`(전이 단계), `<Target>.$create`(create 단계)로 센다. 원자 묶음 안의 compose도 센다. 집계 읽기 `Res.name`은 `Res.name`과 `Res` 둘로 센다: `actions: ["Secret"]`은 집계까지 덮는다(fail-closed 선택. 집계만 좁히려면 `Secret.total`). 중첩 관계 읽기는 루트 resource만 action이고 나머지는 한계로 문서화(관계 쪽은 `rows read when`이 책임) | 같은 시험(compose 전이·create·atomic, 집계) + 단위 `streams_composes_and_aggregates_cannot_slip_past_an_action_policy` |
| F3 시작 검증 | `actions`는 `read`, `write`, `extension`, `operation`, `managed` route에만 허용(`ACTION_ROUTES`), 이름은 정의에 있어야 한다(resource, `Res.전이`, `Res.집계`, `Res.extension`, `Res.$create|$compose|$upsert`, operation). 위반은 `AUTH_CONFIG`. 형식 검사는 `RoutePolicy::validate`(기존 경로), 정의 대조는 `validate_actions_against_facts`를 PostgreSQL `serve`, MySQL `serve`, `aip service preflight`가 호출한다 | preflight 시험에 무효 사례 6개(session에 actions, 여러 route 중 하나가 realtime, 오타 resource, 없는 전이, 공유 jwks 2개)와 유효 사례 하나에 `actions: ["Item"]`. 단위 `actions_are_checked_against_the_definition_and_only_on_routes_that_carry_them` |
| F4 `accounts enable`이 `auth.issuer`를 씀 | `set_disabled`의 enable 분기도 `idp_config::accounts_issuer(config)`. 같은 issuer로 대기(min_iat)도 본다 | `accounts_disable_and_enable_round_trip_in_the_accounts_own_issuer_and_leave_external_principals_alone`: 같은 subject 문자열의 staff principal(다른 actor)이 disable·enable 전후로 `enabled`·`min_iat` 그대로, 계정 principal은 `false`→`true`, enable 뒤 로그인 성공 |
| F5 정책이 너무 늦다 | credential 종류 판정을 인증 직후(tenant 조회, 본문·계약 검증, 나머지 admission 전)로 옮겼다. `/session`은 `default`를 허용하지 않는 정책이 있으면 자동 provisioning 대신 `verify_session`만 한다(`allows_provisioning`). REST 별칭만 본문이 네이티브 모양이 되는 뒤에 action 단계를 둔다(route 수준은 앞). raw object 경로는 `admission` 앞에서 route 수준 판정 | `the_credential_kind_is_judged_before_the_contract_and_the_body`(깨진 계약 헤더+엉뚱한 본문에서 partner·익명은 정책 거절, staff는 다른 답), 같은 시험 파일의 `/session` 정책 시험. 단위 `provisioning_is_allowed_only_when_the_session_route_admits_the_default_issuer`. **자동 provisioning 종단 시험은 하지 않았다**(provisioning은 옛 `group` 테이블과 `username` 컬럼이 있는 스키마를 요구해 이 fixture에 없다. 판정 함수와 분기만 단위 수준) |
| F6 미적용 경로 문서 | `IDP-RUNBOOK`의 한계에 적었다: `/auth/*` 자격 증명 경로, webhook, `/metrics`, health, 토큰 없는 브라우저 WebSocket의 route 수준 판정(첫 프레임 뒤에만), Socket.IO는 `other`로 분류되지만 `realtime` 정책만 적용, `/status`·`/jobs/status|result`는 route 수준만 | 문서 |
| F7 운영 명령 | `auth.issuers`가 있으면 `principal bind|revoke`에서 `--issuer` 생략을 `BAD_PRINCIPAL`로 거부(`idp_config::resolve_issuer`, 기존 코드). `revoke`는 같은 actor의 남은 principal(`remainingPrincipalsOfActor`, 50개까지)을 출력(`principal_links.rs`, PostgreSQL). 두 발급자(또는 `auth.jwks`)가 같은 키 집합(같은 파일, `./`·심볼릭 링크 차이 포함, 같은 URL)을 쓰면 `AUTH_CONFIG`. `ACCOUNT_KINDS`는 `spike_v6_transport::route_policy`에만 두고 `aip_auth::multi`가 재수출. `oauth --issuer` 생략은 `auth.issuer`이고 스케줄·webhook·outbox·메시지 handler의 서비스 principal 발급자도 `auth.issuer`임을 문서에 적었다 | `revoking_one_principal_lists_the_others_of_the_same_actor`, 기존 시험이 `--issuer`를 명시하도록 바뀌었고 생략 거부를 단언, `aip-auth` `the_shape_of_auth_issuers_is_checked_before_anything_is_read`에 공유 키 집합 4건, 단위 `with_several_issuers_bind_and_revoke_must_name_theirs` |
| F8 MySQL | `credentials`(로그인 세션) 모드는 로그인이 발급한 `sid` 토큰만 받으므로 `auth.issuers`와 함께 쓰면 `AUTH_CONFIG`로 시작·preflight 모두 거부(`idp_config::login_session_rules`, 기존 preflight 메커니즘 `auth_shape_problem` 재사용). 이 모드의 내장 토큰은 `auth.issuer`의 것이라 종류가 `default`임을 문서에 적었다 | 단위 `the_login_session_mode_refuses_extra_issuers`. 실제 MySQL로는 돌리지 않았다 |

실행하지 않은 것(추가): 자동 provisioning 종단(위), 실제 MySQL, 쿠키 없는 브라우저 WebSocket.
