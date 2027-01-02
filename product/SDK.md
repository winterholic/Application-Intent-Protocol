# `@aip/sdk` 배포 빌드 계약

이 문서는 운영 앱이 TypeScript SDK를 tarball로 설치할 수 있게 하는 빌더의 검수 기준이다. 빌더는 `npm publish`를 실행하지 않는다. 공개 registry publish는 태그가 push됐을 때 `release.yml`만 하며 소유자 승인(environment `release`)을 거친다([INSTALL](INSTALL.md)). 패키지 이름과 버전의 원천은 아래 "버전과 이름의 원천"에 있다. 패키지 API는 기존 typed transport와 cache를 그대로 재사용하며 새 API 복제본이나 spike 소스 이동을 만들지 않는다.

## 8개 검수 관문

1. **공개 API**: `product/sdk/index.ts`는 `connect`, `WriteUnsettled`, generic SDK 타입과 durable contract 타입을 공개한다. `connect`는 base URL, 운영 JWT access token, 생성된 binding, 선택적 fetch 구현을 공통 typed transport에 전달한다. Durable descriptor가 있을 때 `jobs`, `files`, `events` client를 붙인다.
2. **동일 구현 재사용**: 빌드 입력은 제품 entry와 기존 spike의 TypeScript 의존 closure다. SDK 로직을 복사하거나 spike 원본을 이동·수정하지 않는다.
3. **완전한 산출물**: 로컬 TypeScript compiler로 JavaScript와 declaration을 함께 만들고, package에 필요한 runtime/type 의존 closure를 모두 담는다. 산출물의 상대 import가 package 밖으로 나가지 않는다. 재배치 전에 모든 인식된 상대 import의 실제 emitted 파일을 검사한다. JS는 JS 파일, 선언의 `.js` 또는 `.ts` specifier는 대응 `.d.ts`가 필요하며 누락이면 출력 파일 작성 전에 실패한다.
4. **설치 가능한 패키지 메타데이터**: tarball은 이름 `@aip/sdk`(기본값, 설정으로 바뀜), 버전은 Cargo workspace 버전(1.0.0), ESM 형식이며 root `exports`가 JavaScript와 TypeScript declaration을 가리킨다. `private`이 아니고 `license`, `repository`, `files`, `README.md`, `LICENSE`를 갖춰 publish할 수 있다. tarball에 spike 내부 경로(`spikes/...`)는 없다: 정식 빌더는 `product/sdk/` 아래에서 생성된 산출물만 허용하고 `product/sdk/`(진입점), `product/sdk/engine/`, `product/sdk/transport/`의 상대 import를 검증·정리한다. 역사적 Spike 산출물의 재배치 규칙은 별도 호환 검증으로 유지되지만 정식 제품 빌더는 그 경로를 거부한다. 빌드는 `npm publish`를 실행하지 않는다.
5. **오프라인 소비자**: `npm pack --offline` 후 별도 소비자 디렉터리에서 `npm install --offline`이 가능하고, 설치된 root export를 Node가 import할 수 있다.
6. **운영 인증과 전송 통합**: ephemeral RSA key로 만든 JWT access token을 설치 SDK가 전달하고 서비스가 검증한다. 테스트는 세션 확인, typed read, 두 번째 read의 공통 cache hit, typed write, write 뒤 cache 무효화, 멱등 키 재생을 실제 service endpoint로 확인한다.
7. **엄격한 타입 공개**: 설치된 package declaration으로 NodeNext strict consumer가 통과하고, 계약에 없는 field/enum value를 사용하면 음성 대조 typecheck가 실패한다.
8. **출력 소유권과 실패 처리**: `--out <fresh-directory>`만 허용한다. 기존 디렉터리·파일·symlink를 거부하고 내용을 보존한다. 빌드 중 실패하면 이번 실행이 만든 출력 디렉터리만 정리한다.

운영 통합 확인은 임시 owned PostgreSQL schema와 임시 JWKS 파일을 사용한다. principal 폐기 뒤 같은 JWT가 `/session`에서 거부되는지 확인하고, 테스트가 초기화한 schema만 정리한다. JWT 개인키는 메모리에서 생성·사용하고 출력하거나 파일로 저장하지 않는다.

## 실행

저장소 루트 `aip/`에서 다음과 같이 실행한다.

```sh
npm ci --prefix product/sdk-toolchain --ignore-scripts --no-audit --no-fund
node product/tools/build-sdk.mjs --out /tmp/aip-sdk-pkg
node --test product/tests/sdk-package.test.mjs
node --test product/tests/package-boundaries.test.mjs
cargo build -p aip-cli --locked
node --test product/tests/service-smoke.test.mjs
node product/tools/package.mjs
```

첫 명령은 lockfile에 기록된 로컬 compiler와 타입 의존성을 설치한다. SDK 소비자에게 이 빌드 의존성이 필요하지는 않다. Compiler가 없거나 실행할 수 없으면 builder는 출력 디렉터리를 만들기 전에 `SDK_TOOLCHAIN_MISSING`과 설치 명령을 반환한다. 초기 의존성 설치에는 registry 또는 준비된 npm cache가 필요하며, 설치된 도구를 사용하는 pack/install 검사는 offline으로 실행한다.

테스트는 임시 디렉터리에서 offline pack/install과 독립 소비자를 구성하고 종료 시 임시 파일을 제거한다. 빌드 결과물은 호출자가 소유하는 fresh output 디렉터리에만 기록된다.

`package.mjs`는 `product/dist/<UTC timestamp>/`를 새로 만들며 root `target/debug/aip`, 설치 가능한 SDK tarball, 비밀 없는 설정 예시, 정본 app/Node/Python extension 예제와 artifact/source SHA-256 manifest를 담는다. `--out <fresh-directory>`로 별도 위치를 지정할 수 있다. artifact README에는 worker 기본 off, `Event.confirm` opt-in, 현재 macOS `MacNetDeny` 제약을 적는다.

패키징은 시작 시 소스 목록과 해시, 기존 실행 파일의 해시를 기록한다. SDK 빌드와 파일 복사 뒤 입력을 다시 확인하고, 복사한 실행 파일·예시의 해시도 비교한다. 입력 추가·삭제·수정이나 실행 파일 교체를 감지하면 변경 경로와 `SOURCE_CHANGED`를 반환하고 이번 실행의 출력을 정리한다. 필수 소스나 Cargo manifest가 없으면 SDK 빌드 전에 `SOURCE_MISSING`을 반환한다. `package-boundaries.test.mjs`는 독립 임시 저장소에서 이 경계를 재현하며 공용 DB와 `target/`를 사용하지 않는다.

이 검사는 workspace 잠금이나 빌드 provenance를 제공하지 않는다. 검사 사이에서 변경됐다가 원복된 소스는 감지하지 못할 수 있으며, 기존 실행 파일이 현재 소스에서 빌드됐다는 보증은 별도 검증이 필요하다.

## 버전과 이름의 원천

- **버전**: 루트 `Cargo.toml`의 `[workspace.package] version` 하나가 원천이다. Core(`aip --version`), TypeScript SDK, Python SDK가 같은 숫자를 쓴다(lockstep). `product/tools/version.mjs`가 이 값을 읽고, TypeScript 빌드, 패키징, smoke, 시험이 모두 여기서 파생한다. Python은 `pyproject.toml`과 `aip_sdk.__version__`에 값을 써야 하므로 `node scripts/sync-version.mjs`가 복사하고, `node scripts/check-versions.mjs [--tag vX.Y.Z]`가 어긋나면 실패한다. 사전 릴리스는 `1.0.0-rc.N`이며 Python에서는 PEP 440 `1.0.0rcN`으로 변환한다.
- **이름**: `product/release.config.json` 한 곳에서만 정한다. 기본값은 npm `@aip/sdk`, PyPI `application-intent-protocol-sdk`, Python import `aip_sdk`다. 환경 변수 `AIP_NPM_PACKAGE`, `AIP_PYPI_PACKAGE`가 시험용으로 덮어쓴다. 이름을 바꾸면 `node scripts/sync-version.mjs`로 Python 파일에 반영한다. **최종 이름은 소유자 승인 대상이며 현재 값은 잠정이다**(npm `@aip` scope의 소유는 확인되지 않았고, PyPI 이름은 미등록 상태일 뿐 선점하지 않았다). 생성 binding의 `--sdk-import` 기본값(`@aip/sdk`)을 바꾸려면 호출 때 `--sdk-import <새 이름>`을 준다. 패키징 도구와 smoke는 설정 이름을 넘긴다.
- **SDK 자기 버전**: `SDK_VERSION`, `SDK_IDENTITY`(TypeScript), `aip_sdk.SDK_IDENTITY`(Python)가 노출되고 모든 요청의 `x-aip-sdk` 헤더로 간다. 서버는 로그와 진단에만 쓰며 거부하지 않는다([COMPATIBILITY](../COMPATIBILITY.md#sdk-버전-식별)). TypeScript의 `product/sdk/version.ts`는 `scripts/sync-version.mjs`가 쓴다.
- **protocol 경고**: Python `discover()`는 서버 `/capabilities`의 `protocol` major가 다르면 `AipProtocolWarning`을 낸다(예외 아님). TypeScript는 `protocolWarning(serverProtocol)`을 공개한다([COMPATIBILITY](../COMPATIBILITY.md)).
- **protocol 표지**: npm `package.json`의 `aip.protocol`, Python `aip_sdk.PROTOCOL`이 이 SDK의 protocol(`aip-protocol/1.0`)을 표시한다. 대응 표는 [COMPATIBILITY](../COMPATIBILITY.md)다.

## resource 독립 operation

생성 binding에 operation이 있으면 같은 `connect`가 `.operation(name, input)`을 제공한다. `OperationBinding`과 `OperationDescriptors`를 package root에서 export한다. 입력·출력·범위·계약 지문과 세션 교체 검사를 공통 transport에 연결한다. 실제 문법·인증·DB 의존·실패 경계는 [EXECUTION](EXECUTION.md)을 따른다. 설치 SDK smoke는 Node/Python과 safe/decimal 조합에서 Unicode 계산과 범위 밖 입력 거부도 확인한다.

CLI나 compiler 변경 뒤 service smoke·패키징 전에 위 `cargo build`를 실행한다. package 도구는 기존 실행 파일을 복사하므로 SDK 소스만 최신이라고 해서 생성 계약도 최신인 것은 아니다.

## 읽기 질의 모양

TypeScript와 Python SDK는 같은 JSON 질의를 서버에 보낸다. TypeScript는 생성 binding이 모양을 타입으로 검사한다. Python 생성 binding은 resource마다 `<Resource>Query` TypedDict(`select`, `filter`, `sort`, `limit`, 열었을 때만 `offset`·`after`, 관계 select)를 만들어 정적 검사기가 모양을 검사하고, 서버가 최종 검사한다. 생성하지 않은 동적 `client.read(dict)`는 그대로 쓸 수 있다. 모양을 알면 `.d.ts`를 읽지 않아도 된다.

```ts
const page = await client.read({
  read: "TodoList",                                    // expose read가 있는 resource
  select: [
    "id", "title",                                     // 공개한 필드
    { owner: { select: ["id", "name"] } },             // N:1 관계: 관계 이름을 키로 하는 객체와 그 안의 select
    { items: { select: ["id", "done"], limit: 20 } },  // 1:N 관계: select와 limit(정의 상한 이하). 자식 안의 관계는 열리지 않는다
  ],
  filter: [{ field: "done", op: "eq", value: false }], // 항상 {field, op, value}의 배열. 정의의 `filter done.eq`로 연 연산만 쓴다
  sort: [{ field: "createdAt", dir: "desc" }],         // {field, dir}의 배열. dir은 "asc"(기본) 또는 "desc"이고 field는 `sort`로 연 것
  limit: 20,                                           // 정의의 budget rows 이하
});
page.rows;                                             // [{ id, title, owner: {...}, items: [...] }]
```

```python
rows = client.read({
    "read": "TodoList",
    "select": ["id", "title", {"owner": {"select": ["id", "name"]}}, {"items": {"select": ["id", "done"], "limit": 20}}],
    "filter": [{"field": "done", "op": "eq", "value": False}],
    "sort": [{"field": "createdAt", "dir": "desc"}],
    "limit": 20,
})   # Python은 rows 목록을 돌려준다(TypeScript는 {rows, cached, stale})
```

- 관계의 필드는 `select`에 객체로 넣는다(`{owner: {select: [...]}}`). `"owner.id"` 같은 점 표기는 필드 이름이 아니므로 `WIRE.FIELD_NOT_EXPOSED`다. 문자열 `"owner"`는 관계 필드 자체(참조한 행의 Id)다.
- `filter`는 객체가 아니라 `{field, op, value}`의 배열이다. 연산 이름(`eq`, `prefix`, `lte`, `in` 등)은 정의의 `filter <field>.<op>` 선언이 연 것만 쓸 수 있고, 열지 않은 필터는 `WIRE.FILTER_NOT_ALLOWED`다. 배열이 아닌 객체(`filter: {title: "al"}`)는 `WIRE.BAD_REQUEST`다. `in`의 값은 배열(상한 50), `isNull`의 값은 bool이다.
- 정렬 방향 키는 `direction`이 아니라 `dir`이다(`direction`은 `WIRE.UNKNOWN_KEY`).
- 다음 쪽은 `offset`(정의가 허용한 resource만) 또는 `after`(cursor를 연 resource만)로 연다. `after`는 객체이고 키는 **요청의 `sort`에 쓴 필드 전부와 `id`**다: `sort: [{"field":"rank","dir":"asc"}]`이면 `after: {"rank": 30, "id": "3"}`(마지막 행의 값), `sort`가 없으면 `after: {"id": "3"}`. 키가 모자라거나 남으면 `WIRE.BAD_CURSOR`다. `limit`은 `expose read`의 `budget { rows N }` 이하여야 하며, 넘으면 잘라 주지 않고 `WIRE.ROWS_EXCEEDED`("limit 4 > budget rows 3")다. 생략하면 `rows`만큼 돌려준다. cursor는 `budget { ...; cursor }`로 연다. `nullableCursor`를 함께 선언하면 nullable 정렬 필드의 `null`을 경계값으로 쓸 수 있다. PostgreSQL의 선언된 관계 정렬 경계도 가시 scalar 또는 `null`을 쓴다. 일반 non-null 필드는 변경되지 않으며 생성 TS/Python 요청 타입과 서버 모두 `null`을 거부한다.
- PostgreSQL의 `Time` 정렬 경계는 이전 행에서 반환된 값을 그대로 `after`에 넣는다. 유효한 4자리 연도의 입력이 UTC 정규화로 10000년 또는 1 BC에 걸쳐 기존 저장 조회 형식(`10000-01-01T01:30:00+00:00`, `0001-12-31T22:30:00+00:00 BC`)으로 반환된 경우에도, 선언된 직접/관계 Time 정렬의 다음 페이지에서 그 정확한 UTC 값을 사용할 수 있다. 달력·시각·최대 6자리 소수초를 검증하며 일반 쓰기·필터 Time 입력이나 MySQL의 지원 범위를 확장하지 않는다.
- Id는 생성 binding의 wire를 따른다(`decimal-string-v13`은 문자열, `safe-number-v13`은 숫자).

## 익명 호출과 빈 토큰

로그인하지 않은 호출은 토큰 자리에 `null`(TypeScript) 또는 `None`(Python)을 준다. 서버의 `/session`은 그때 `{principal: {actorId: null}}`을 돌려주고, 읽기는 행 정책이 익명에게 허용한 행만 보인다.

```ts
const anonymous = connect(url, null, binding);   // 익명
const signedIn = connect(url, accessToken, binding);
```

빈 문자열(`""`, 공백만 있는 문자열)과 `undefined`(환경 변수가 설정되지 않은 경우)는 "토큰 없음"이 아니다. 두 SDK는 요청을 보내기 전에 `CLIENT.INVALID_TOKEN`으로 거절하고 메시지가 `null`/`None`을 쓰라고 말한다. 예전에는 서버의 세션 응답과 계약이 맞지 않는다는 `CLIENT.PROTOCOL_ERROR "세션 응답 계약 오류"`로 보여 원인이 가려졌다. `replaceSession`·`replace_session`에 빈 토큰을 줘도 같다. 근거 테스트: `spikes/spike-v6-transport/client/extension-rejection.test.ts`, `product/tests/python_sdk_test.py`의 `ExtensionAndTokenTest`.

## 자체 계정 로그인과 API 키 (`createAccounts`, `create_accounts`)

서비스의 자체 계정 provider가 `/auth/*` 라우트(모두 POST·JSON, refresh token은 HttpOnly 쿠키, access token은 응답 본문)를 제공할 때, 앱이 로그인·토큰 보관·만료 시 재발급·로그아웃을 직접 쓰지 않도록 두 SDK에 같은 계정 클라이언트를 둔다. 서버가 모든 결과를 정한다. SDK는 자격 증명을 나르고 연결된 클라이언트를 계속 쓸 수 있게 유지할 뿐이다.

현재 상태: MySQL 어댑터(`crates/aip-service/src/mysql_auth.rs`)와 PostgreSQL 내장 계정 provider(`crates/aip-service/src/pg_accounts.rs`, [ACCOUNTS.md](ACCOUNTS.md))가 같은 라우트 계약(상태 코드, `{ok, code, reason}` 거절, 토큰 응답, 쿠키 형식)을 제공한다. 이 클라이언트는 두 경우를 모두 시험했다. 프로세스 안 HTTP 서버가 두 계약을 재현한 시험(`sdk-accounts*.test.*`)과, 실제 `aip service serve`를 실제 PostgreSQL에 띄워 가입·로그인·생성 binding 읽기·실제 토큰 만료·재발급·로그아웃·API 키·비밀번호 찾기를 돌리는 시험(`sdk-accounts-service.test.mjs`)이다. MySQL 서버에 붙여 본 시험은 이 패키지에 없다.

```ts
const accounts = createAccounts({ base: url });            // Node·스크립트: refresh 쿠키는 메모리에만 둔다
await accounts.logIn({ email, password });                  // signUp, logOut, reissue, resume, checkEmail
const client = await accounts.connect(binding);             // connect()가 돌려주는 typed client와 같은 타입
await client.read(query);                                   // 만료되면 재발급 한 번 뒤 같은 호출을 다시 실행한다

// 로그아웃 상태의 "비밀번호 찾기"(PostgreSQL provider): 세션 없이 세 단계
await accounts.requestPasswordRecovery({ email });                                // 항상 같은 성공. 메일은 계정이 있을 때만 나간다
const { resetToken } = await accounts.verifyRecoveryCode({ email, code });        // 메일로 받은 6 또는 8자리 코드
await accounts.recoverPassword({ email, resetToken, newPassword });               // 그 계정의 모든 세션이 끝난다. 로그인은 따로 한다
```

```python
accounts = create_accounts(url)
accounts.log_in(email, password)                            # sign_up, log_out, reissue, resume, check_email
client = accounts.connect(fingerprint)
client.read(query)

accounts.request_password_recovery(email)                   # 비밀번호 찾기 세 단계(세션 없이)
token = accounts.verify_recovery_code(email, code)["resetToken"]
accounts.recover_password(email, token, new_password)
```

| 동작 | 규칙 |
|---|---|
| 요청에 붙는 토큰 | 연결된 클라이언트의 모든 호출이 현재 access token을 `Authorization: Bearer`로 보낸다. 쿠키는 `/auth/*`에만 간다. 쿠키 범위는 서비스가 준 `Path`(기본 `/auth`)이며 메모리 보관소가 경로 일치를 확인한다 |
| 만료 | 서버가 토큰을 HTTP 401 또는 `{ok:false, code:"WIRE.TOKEN_EXPIRED"|"WIRE.UNAUTHENTICATED"}`로 거절하면 재발급을 **한 번** 하고 거절된 호출을 한 번 다시 실행한다. 동시에 거절된 호출은 재발급 하나를 공유한다. 새 토큰으로도 거절되면 서버의 거절이 그대로 올라온다 |
| 쓰기 재시도 | 인증 거절은 서버가 실행하지 않았다는 확정 응답이다. 그래도 쓰기는 기존 멱등 규칙을 따른다: 같은 본문의 미확정 쓰기는 기존 key로 다시 보내고(`WriteUnsettled`), 새 key로 한 번 더 실행하지 않는다. 시험은 동시 만료에서도 쓰기 실행이 정확히 한 번임을 센다 |
| 세션 세대 | 새 토큰은 연결된 클라이언트의 `replaceSession`·`replace_session`으로 넘어간다. 같은 principal 확인, 세대 증가, 이전 세대 응답 폐기, 미확정 쓰기 복구는 기존 전송이 한다. 재발급이 다른 principal을 돌려주면 그 클라이언트는 `principal-changed`로 폐기되고 새 클라이언트를 만들어야 한다. 연결된 클라이언트의 `replaceSession`은 직접 부르면 `managed-session`이다 |
| 재발급 실패 | refresh token이 없거나 만료·재사용·폐기(`401`)이면 세션을 지우고(쿠키 포함) `session-ended`를 던진다. 이후 호출은 네트워크 없이 `signed-out`이다. 연결 끊김·`5xx`는 세션을 지우지 않는다 |
| 로그아웃 | 서버에서 세션을 폐기하고 로컬은 항상 지운다. 서버에 닿지 않으면 로컬을 지운 뒤 `network` 오류를 던진다 |
| 서버 세션 쿠키 모드 | 서비스가 `accounts.session.mode: "cookie"`([ACCOUNTS.md](ACCOUNTS.md))일 때 `createAccounts({ base, session: "cookie" })`(`create_accounts(url, session="cookie")`). 서버가 주는 불투명 세션 쿠키 하나가 자격 증명이다. 토큰 모드와 다른 점: (1) `accessToken()`은 항상 `null`/`None`이고 `sessionMode`(`session_mode`)는 `"cookie"`다. (2) 세션 쿠키로 행동하는 모든 호출(연결된 클라이언트의 읽기·쓰기, `reissue`, `logOut`, 로그인한 계정의 이메일·비밀번호 경로)에 `X-AIP-Session: 1`을 붙인다. 서버는 이 헤더가 없는 쿠키를 자격 증명으로 쓰지 않는다(CSRF 방어). 로그인, 가입, 주소 확인과 세션 없는 비밀번호 찾기는 헤더도 쿠키도 보내지 않아, 끝난 쿠키가 남아 있어도 막히지 않는다. (3) 쿠키는 `/` 경로로 모든 호출에 간다. 브라우저에서는 `credentials: "include"`로 브라우저가 붙이고, Node·Python은 보관소의 쿠키를 `cookie` 헤더로 보낸다. (4) `reissue()`는 토큰을 만들지 않고 세션이 살아 있는지 확인하며 유휴 기간을 민다. `resume()`은 같은 확인이다(쿠키가 없거나 끝났으면 `null`). (5) 서버가 호출을 거절하면 재발급 없이 곧바로 세션을 지우고 `session-ended`를 던진다. (6) 연결된 클라이언트는 만든 시점의 로그인에 묶인다. 로그아웃이나 새 로그인 뒤 그 클라이언트는 `principal-changed`이고 새로 `connect`해야 한다. (7) 이메일·비밀번호 경로는 bearer 대신 쿠키와 헤더로 간다. 서버 모드와 다르면(토큰 서버에 `cookie` 클라이언트 또는 반대) 로그인 응답이 계약과 맞지 않아 `protocol`이다. API 키와는 함께 쓸 수 없다(`api-key-mode`) |
| 브라우저 | `cookies: "browser"`(기본은 `document`가 있을 때)는 `credentials: "include"`로 브라우저가 HttpOnly 쿠키를 다룬다. 새로 고침 뒤에는 `await accounts.resume()`으로 세션을 되살린다(쿠키가 없으면 `null`) |
| 쿠키 보관 | Node·Python 기본은 메모리이며 디스크에 쓰지 않는다. 직접 넘기는 보관소는 `load()`·`save(record)`만 구현한다(`cookies: store`, `cookies=store`) |
| API 키 | `createAccounts({ base, apiKey: "aipk_..." })`(`create_accounts(url, api_key=...)`)는 키를 bearer 값으로 보내고 재발급을 끈다. 로그인 계열 호출과 `cookies` 옵션은 `api-key-mode`로 거절하며 요청을 보내지 않는다. 서버가 키를 거절하면 그 오류가 그대로 올라온다 |
| 이메일·비밀번호(로그인한 계정) | `sendEmailVerification`, `verifyEmail({code})`, `requestPasswordReset`, `confirmPasswordReset({code})`(→ `{resetToken}`), `changePassword({resetToken, newPassword})`. 모두 로그인한 계정의 bearer가 필요하다. `requestPasswordReset`과 `sendEmailVerification`은 같은 라우트다. 메일 설정이 없는 서비스는 `not-enabled`다 |
| 비밀번호 찾기(로그아웃 상태) | `requestPasswordRecovery({email})`, `verifyRecoveryCode({email, code})`(→ `{resetToken}`), `recoverPassword({email, resetToken, newPassword})`(Python: `request_password_recovery(email)`, `verify_recovery_code(email, code)`, `recover_password(email, reset_token, new_password)`). PostgreSQL provider의 세션 없는 변형이며 bearer와 쿠키를 보내지 않는다(이미 로그인한 클라이언트가 불러도 자기 세션은 그대로다). 요청은 주소가 있든 없든 같은 성공이라 "메일이 나갔다"는 뜻이 아니다. 코드는 6 또는 8자리이고 SDK는 길이를 제한하지 않는다(서버가 정한다. 틀린 코드, 잠긴 코드, 없는 주소는 모두 같은 `verification-invalid`). 재설정이 끝나면 서버가 그 계정의 모든 세션을 끝내므로, 그 계정으로 로그인해 있던 클라이언트는 다음 호출에서 `session-ended`를 받는다. `recoverPassword`는 로그인하지 않는다. `logIn`을 따로 부른다. API 키 모드에서는 `api-key-mode`로 거절한다. MySQL 어댑터에는 이 라우트가 없어 `not-enabled`·`unauthenticated` 등 서버의 거절이 그대로 올라온다 |

오류는 `AccountError`(Python은 `AipError`의 하위 클래스)다. `kind`로 분기한다: `invalid-credentials`, `email-taken`, `invalid-input`, `account-disabled`, `verification-invalid`, `too-many-attempts`, `rate-limited`, `signup-closed`, `resend-too-soon`, `not-enabled`, `unauthenticated`, `session-ended`, `signed-out`, `already-signed-in`, `api-key-mode`, `invalid-api-key`, `principal-changed`, `managed-session`, `unavailable`, `network`, `protocol`, `rejected`. `code`는 서버의 `WIRE.*` 또는 SDK의 `CLIENT.*`, `reason`은 서버가 준 짧은 사유(`invalid_credentials`, `refresh_token_reused`, `signup_closed`, `resend_too_soon`, `name_required` 등), `status`는 HTTP 상태다. 메시지는 고정 문장이며 토큰·쿠키·비밀번호·재설정 토큰 값은 오류·메시지·결과에 들어가지 않는다. `accessToken()`(`access_token()`)만 값을 돌려주므로 SDK가 관리하지 않는 전송(WebSocket)에 넘길 때만 쓰고 비밀로 다룬다.

한계:
- 구독(`subscribeRead`, `stream`, WebSocket)은 재시도하지 않는다. 시작 시점의 토큰을 쓰므로 만료로 끝나면 다시 구독한다. 쿠키 모드에는 넘겨받을 토큰이 없고 브라우저 WebSocket은 `X-AIP-Session` 헤더를 붙일 수 없어, 쿠키 모드의 클라이언트로는 WebSocket 구독을 쓰지 않는다(토큰 모드를 쓴다).
- 연결은 로그인한 상태에서 만든다. 익명 호출은 `connect(url, null, binding)`이다. 로그인 중에 `logIn`·`signUp`을 또 부르면 `already-signed-in`이다(먼저 `logOut`).
- `signUp`의 `name`은 선택이다. 표시 이름이 있는 actor를 쓰는 서비스는 없으면 `name_required`(`invalid-input`), 표시 이름이 없는 서비스는 보내면 `unknown_field`로 거절한다. 서비스가 가입을 닫았으면 `signUp`과 `checkEmail`은 `signup-closed`다. 로그인한 계정이 코드를 다시 요청했는데 간격 안이면 `resend-too-soon`이다. 새 service reason `name_required`, `account_invalid`, `email_required`, `rate_limited`는 기존 kind(`invalid-input`, `rate-limited`)에 들어가고 `reason`으로 구분한다.
- 두 SDK의 요청 순서·본문·결과는 같은 서버로 비교했다(`product/tests/sdk-accounts-parity.test.mjs`, 비밀번호 찾기 단계 포함). 시험: `sdk-accounts.test.ts`, `python_sdk_accounts_test.py`, `sdk-accounts-types.test.mjs`. 쿠키 모드는 `sdk-accounts-cookie.test.ts`(TypeScript, 서버 모형 `fixtures/accounts-cookie-mock-server.mjs`)와 `sdk-accounts-cookie-parity.test.mjs`(두 SDK가 같은 서버 모형에 보낸 요청과 결과 비교, Python 쪽은 `sdk_accounts_cookie_parity_driver.py`)가 확인한다.
- 실제 서비스 시험 `product/tests/sdk-accounts-service.test.mjs`는 전용 PostgreSQL(`AIP_TEST_DATABASE_URL`)과 제품 바이너리(`AIP_BIN` 또는 `$CARGO_TARGET_DIR/debug/aip`)가 필요하고 `tools/verify.sh`에 있다. access token 수명을 3초로 두고 실제로 만료시켜, 재발급이 정확히 한 번 일어나고(서버의 refresh 토큰 회전 수로도 센다) 동시 읽기가 재발급 하나를 공유하며, 서버에서 세션을 끝내면 `session-ended`가 한 번의 재발급 시도 뒤에 나오는 것을 확인한다. Python SDK도 같은 서비스에서 같은 여정을 돈다. 같은 파일이 쿠키 모드 서비스를 따로 띄워 두 SDK로 쿠키만으로 읽기, 상태 확인, 유휴 종료, 로그아웃, 비밀번호 재설정으로 인한 다른 기기 세션 종료를 확인한다.

## 쓰기 확장과 create 호출, 업무 거절

| 하는 일 | TypeScript | Python |
|---|---|---|
| 쓰기 확장 호출 | `client.writeExtension("Order.place", input, {key})` | `client.write_extension("Order.place", input, key=...)`, 생성 helper `write_order_place(client, input, key=...)` |
| 행 하나 만들기 | `client.bundle({atomic: [{create: "Task", values}]}, {key})` | `client.create("Task", values, key=...)`, 생성 helper `create_task(client, values, key=...)` |
| 여러 연산을 한 번에 | `client.bundle(...)`, `client.compose(...)` | `client.bundle(...)`, `client.compose(...)` |

Python의 `write_extension`과 `create`는 `apply`와 같은 키 복구를 쓴다. 응답이 유실되면 같은 key와 본문으로 다시 보내고, 끝내 확정하지 못하면 `WriteUnsettled`다. `create`는 만든 행의 id를 `result["created"][0]["id"]`로 돌려준다. `aip service gen --lang python`은 정의의 `expose create`마다 `<Resource>CreateValues` TypedDict와 `create_<resource>()`를, 공개한 쓰기 확장마다 `<Resource><Extension>WriteInput`·`WriteOutput` TypedDict와 `write_<resource>_<extension>()`을 만든다. `internal` 확장은 만들지 않는다. 생성기가 모르는 필드 타입은 `Any`로 둔다. 반환 값은 `<Prefix>WriteResult`(`<Prefix>WriteOk | WriteFailure`)이고 `create_*`는 `<Resource>CreateResult`, `apply_*`는 `<Resource>ApplyResult`, `upsert_*`는 `<Resource>UpsertResult`다. 성공은 `"ok": Literal[True]`, 실패는 `aip_sdk.WriteFailure`(`"ok": Literal[False]`)라서 `if result["ok"] is True:`로 좁힌다(mypy와 pyright 모두 이 형태를 좁힌다. `if result["ok"]:`는 pyright가 좁히지 못한다). 확정하지 못한 쓰기는 값이 아니라 `WriteUnsettled` 예외다. TypeScript에는 `create` 전용 메서드가 없고 `bundle`로 만든다(두 SDK의 create 동작은 같다). 근거 테스트: `spikes/spike-v5-sdk/tests/python_create_write_helpers.rs`.

**업무 거절.** 쓰기 확장이 업무 규칙으로 호출을 거절하면 호출자는 `WIRE.EXTENSION_REJECTED`, 확장이 고른 업무 코드 `appCode`, 사용자에게 보일 문장 `msg`를 받는다. 확장 안에서는 `throw ctx.reject("INSUFFICIENT_STOCK", "재고가 부족합니다")`(Node) 또는 `raise ctx.reject("INSUFFICIENT_STOCK", "재고가 부족합니다")`(Python)를 쓴다. 코드 버그로 난 예외는 이 경로가 아니고 그대로 `WIRE.EXTENSION_ERROR`다. 자세한 규칙은 [관리형 실행](MANAGED-EXECUTION.md)의 "업무 거절" 절을 따른다.

```ts
const result = await client.writeExtension("Order.place", { id: "7" }, { key: "place-7" });
if (!result.ok && result.code === "WIRE.EXTENSION_REJECTED") {
  switch (result.appCode) {                        // 확장이 정한 코드로 분기한다
    case "INSUFFICIENT_STOCK": showMessage(result.msg); break;
  }
}
```

```python
from aip_sdk import extension_rejection

result = client.write_extension("Order.place", {"id": "7"}, key="place-7")
if (rejected := extension_rejection(result)):     # 업무 거절이면 ExtensionRejected, 아니면 None
    if rejected.app_code == "INSUFFICIENT_STOCK":
        show(str(rejected))                         # 확장이 준 문장
```

- 거절은 확정된 결과다. `WriteUnsettled`나 pending이 아니고 `retry`는 `never`다. 같은 요청은 업무 상태가 바뀌기 전까지 다시 거절된다.
- 쓰기는 모두 되돌려지고 멱등 기록은 남지 않는다. 같은 key로 다시 보내면 확장이 그때의 상태로 다시 판단한다(재고를 채운 뒤 같은 key로 성공할 수 있다). 거절 결과를 저장해 재생하지 않는다.
- TypeScript의 `WriteExtensionResult` 실패 변형에는 `appCode`와 개발 모드의 `cause`·`detail`이 있고, Python은 실패 결과 dict의 같은 키와 `ExtensionRejected`(`app_code`)·`AipError.app_code`가 있다.
- 확장이 실패했을 때 원인은 운영에서는 서버 로그 줄의 `cause`(`x-request-id`로 찾는다)에, 개발 모드 서버에서는 응답의 `cause`·`detail`에도 있다. 설정은 [관리형 실행](MANAGED-EXECUTION.md)의 "확장 실패의 원인" 절이다.

**정의가 선언한 업무 거절.** 정의에 `error NOT_READY "문장"`과 전이·operation의 `require 조건 else NOT_READY`가 있으면 조건이 거짓인 호출은 `WIRE.RULE_REFUSED`, 선언한 `appCode`, 선언한 `msg`로 거절된다. 확장 없이 정의만으로 쓰는 업무 규칙이다. `allow`를 통과하지 못한 호출자는 이 거절을 받지 않고 기존 `WIRE.FORBIDDEN`·`WIRE.ACCESS_DENIED`·`WIRE.MISSING_TARGET`을 받는다. `from` 실패는 그대로 `WIRE.INVALID_STATE`다. 쓴 것은 모두 되돌려지고 `retry`는 `never`다.

```ts
import { ruleRefusal } from "@aip/sdk";
const result = await client.apply({ apply: "Lot.ship", target: { ids: ["7"] } }, { key: "ship-7" });
const refused = ruleRefusal(result);            // 선언한 거절이면 { appCode, message }, 아니면 undefined
if (refused?.appCode === "NOT_READY") showMessage(refused.message);
// operation 호출은 결과가 아니라 오류를 던진다: catch (error) { error.code === "WIRE.RULE_REFUSED"; error.appCode }
```

```python
from aip_sdk import rule_refusal

result = client.apply({"apply": "Lot.ship", "target": {"ids": ["7"]}}, key="ship-7")
if (refused := rule_refusal(result)):           # 선언한 거절이면 RuleRefused, 아니면 None
    if refused.app_code == "NOT_READY":
        show(str(refused))                        # 선언한 문장
# client.operation(...)은 같은 RuleRefused를 raise한다
```

- job은 enqueue 시점에 `require`를 검사한다. 거절되면 run이 만들어지지 않는다. job 안의 확장이 `ctx.data.apply`에서 거절을 받아 잡지 않으면 호출은 `WIRE.EXTENSION_REJECTED`로 끝나고 같은 `appCode`와 문장이 job 상태의 `rejection`에 남는다.
- `aip service gen --rule-refusals --binding-import <모듈> --out <파일>`(TypeScript는 `--sdk-import`, Python은 `--lang python`)이 선택형 sidecar를 만든다. 전이와 operation마다 받을 수 있는 선언 코드의 합집합 타입과 `applyRefusal(action, result)`·`operationRefusal(name, error)`(Python은 `apply_refusal`·`operation_refusal`)를 준다. sidecar는 binding의 지문을 검사하고 일반 binding 바이트는 바꾸지 않는다. binding 지문은 `error`와 `require`가 바뀌어도 움직이지 않으므로, 낡은 sidecar는 서버의 공개 선언과 비교해 잡는다: `assertRuleContract(await client.declarations())`(Python은 `assert_rule_contract(client.declarations())`)가 다르면 던지고, sidecar의 `ruleContractDigest`(생성 결과 JSON에도 나온다)는 CI에 고정해 둘 수 있다. 선언하지 않은 정의의 facts, 지문, 생성물은 그대로다.

**여러 대상이 한꺼번에 거절될 때(`report: "all"`).** 대상 여러 개를 한 요청으로 보내는 bulk `apply`는 전부 되거나 아무것도 되지 않는다. 거절되면 기본 응답은 첫 거절 하나다. 요청에 `report: "all"`을 더하면 같은 요청이 여전히 전부 되돌려지면서, 거절된 모든 대상을 코드와 함께 `failures`에 담아 한 번에 돌려준다. 옵션이 없는 요청의 응답은 바뀌지 않는다.

```ts
import { bulkFailures } from "@aip/sdk";
const result = await client.apply({ apply: "Lot.ship", target: { ids: ["1", "2", "3"] }, report: "all" }, { key: "ship-batch" });
const failed = bulkFailures(result);     // [{ target: "2", code: "WIRE.RULE_REFUSED", appCode: "NOT_READY" }, { target: "3", code: "WIRE.MISSING_TARGET" }] 또는 undefined
```

```python
from aip_sdk import bulk_failures

result = client.apply({"apply": "Lot.ship", "target": {"ids": ["1", "2", "3"]}, "report": "all"}, key="ship-batch")
if (failed := bulk_failures(result)):    # [{"target": "2", "code": "WIRE.RULE_REFUSED", "appCode": "NOT_READY"}, ...] 또는 None
    ...
# 생성 binding의 요청 타입(`ApplyInput`)은 `report`를 받는다. 생성 helper(`apply_lot_ship`)의 인자는 그대로라 옵션은 client.apply로 보낸다
```

- 최상위 `code`·`appCode`·`msg`는 `report` 없이 받는 것과 같다(ID 순서로 첫 거절 행). `failures`는 거기에 더해지는 목록이다. 항목은 `{target, code}`이고 `WIRE.RULE_REFUSED`일 때만 선언한 `appCode`가 붙는다. 순서는 거절된 행이 ID 오름차순(첫 항목이 최상위 답이 가리키는 행), 그 뒤에 아무도 답하지 못한 대상(`WIRE.MISSING_TARGET`)이 ID 오름차순이다. 목록은 `bulk maxRows`보다 길어질 수 없다(대상 개수가 이미 그 상한 안이다).
- **목록이 담는 범위.** 한 번의 판정에서 나오는 거절만 담는다: `allow`(`WIRE.FORBIDDEN`), `from`(`WIRE.INVALID_STATE`), 선언한 `require`(`WIRE.RULE_REFUSED`), 없거나 보이지 않는 대상(`WIRE.MISSING_TARGET`). `expect`가 낡아서 생기는 낙관적 동시성 충돌과 커밋 시점 검사는 판정 뒤에 하나로 나오므로 목록에 없고 단일 `WIRE.CONFLICT`로 온다.
- **`ids` 대상에만 쓴다.** `where` 대상과 함께 보내면 `WIRE.BAD_REQUEST`다(`where`는 행을 미리 지정하지 않아 목록이 실패한 행의 ID를 열거하게 되기 때문이다). `where` 요청은 옵션 없이 그대로 첫 거절을 받는다.
- 보이지 않는 행과 없는 행은 둘 다 `WIRE.MISSING_TARGET`으로 올라 같은 모양이다. `allow`를 통과하지 못한 대상은 `WIRE.FORBIDDEN`(코드만)이고, 선언한 거절 이름은 `allow`와 `from`을 통과한 행에만 붙는다. `from` 실패는 `WIRE.INVALID_STATE`다. 각 항목의 코드는 그 대상 하나만 보낸 호출이 받는 코드와 같다. 그래서 이 목록은 단일 대상 호출로 알 수 있는 것보다 더 알려 주지 않는다.
- 요청 전체가 거절되는 경우(`WIRE.BULK_LIMIT`, 중복 대상 `WIRE.DUPLICATE_TARGET`, 같은 범위가 아님, 위임·동의, 효과, 커밋 검사)는 목록이 없다. `bulkFailures`·`bulk_failures`는 성공, 옵션 없는 거절, 모양이 틀린 목록에 `undefined`/`None`을 준다.
- 값은 `"all"`뿐이다(`"first"`·`true`·배열은 `WIRE.BAD_VALUE`). 묶음(`atomic`)·조합·확장·job 안의 `apply`는 이 옵션을 받지 않는다(`WIRE.UNKNOWN_KEY`). `report`는 멱등 기록의 요청에 들어가므로 같은 key로 옵션만 빼고 다시 보내면 `WIRE.IDEMPOTENCY_MISMATCH`다. 일부만 적용하는 모드는 없다.
- MySQL 배포도 같은 코드를 쓴다. 실제 MySQL에서의 실행은 이 저장소에서 검증하지 않았다(`NOT_RUN`).

## 부분 수정의 값 (`patch`)

`patch`를 선언한 전이에는 **비어 있지 않은 `values` 객체**가 필요하다. 개별 patch 필드는 생략할 수 있지만 전체 객체를 생략하거나 빈 객체를 보내는 것은 no-op을 요청하는 방법이 아니다. 예를 들어 `Checkout.returnEquipment`가 nullable `returnNote`를 patch로 선언했다면:

```ts
await client.apply({
  apply: "Checkout.returnEquipment",
  target: { ids: [checkoutId] },
  values: { returnNote: "정상 반납" },
}, { key: "return-checkout-42" });
```

nullable 필드를 비우려면 해당 키에 TypeScript의 `null` 또는 Python의 `None`을 명시한다. 그 값을 담은 객체는 빈 객체가 아니다. 다른 patch 필드의 생략은 그 필드를 유지한다. 모든 키를 생략하면 서버에서 `values` 누락(또는 객체가 아닌 값)은 `WIRE.BAD_REQUEST`, 빈 객체는 `WIRE.BAD_VALUE`로 거절하며 수정하지 않는다.

현재 생성 TypeScript 타입은 `values` 객체 안의 patch 키를 선택적으로 표현하므로 빈 객체를 타입 검사만으로 막지 못한다. Python의 생성 요청 TypedDict는 `values`도 `NotRequired`로 표현하지만 생성 helper의 `values` 인자는 필수다. 두 언어 모두 서버의 비어 있지 않은 객체 조건이 최종 계약이다. 이는 현재 타입 표기의 한계이며, 런타임 계약이나 지문 변경을 뜻하지 않는다. 자세한 수정 규칙과 예제는 [일반·부분 수정](GENERAL-UPDATE.md)을 따른다.

## 묶음(bundle)과 조합(compose)

서버가 공개한 동작(`expose apply` 전이, `expose create`, `expose compose`)을 호출자가 골라 한 요청에 묶어 원자적으로 실행한다. 일반 필드 수정은 전이에 명시한 patch 목록으로 열며 [일반·부분 수정](GENERAL-UPDATE.md)을 따른다. 선언 없는 update나 물리 delete는 열리지 않는다. 같은 `/apply` 경로를 쓰므로 멱등 키, 응답 유실 복구, `x-aip-contract` 지문 검사, 커밋 시점 `check`·불변식 재검사가 전이 하나와 같다. 전부 성공하거나 아무것도 바뀌지 않으며, 실패한 묶음은 멱등 결과를 남기지 않는다.

서버 전이·내부 생성/갱신·compose가 일반 비보호 `Text(min..max)` 대상에 동적 원본 필드 값을 복사할 때는 PostgreSQL 저장 형식에 의한 변환 전의 문자 수(Unicode scalar value)를 검사한다. 논리 범위에 맞는 `varchar(max)` 물리 컬럼의 길이 오류나 초과 공백 잘림을 성공 처리하지 않으며, 허용된 쓰기의 범위 위반은 `WIRE.BAD_VALUE`와 전체 롤백이 기본이다. 기존 대상 선택·CAS 충돌·권한 판정의 순서는 유지한다. 외부 create 정책이 실제 저장 행이나 생략된 DB 기본값을 읽으면 저장 후 기존 전체 권한 판정을 원본 범위 판정보다 우선한다. 이 경우 물리 길이 오류가 그 권한 재판정 전에 발생하는 경계는 아직 동일한 일반 값 거절로 승격하지 않으며 기존 실패/미확정 계약으로 남는다. 이는 PostgreSQL의 일반 동적 Text 복사에 한정되며 MySQL, 일반 쓰기 문법이나 DB 기본값 권한의 확대가 아니다.

```ts
const done = await client.bundle({ atomic: [
  { create: "Task", values: { project: "10", author: "1", title: "write", points: 3 } },
  { apply: "Project.archive", target: { ids: ["10"] } },
] }, { key: "close-10" });
if (done.ok) done.created[0].id;           // 만든 행의 id. id 열이 없는 비공개 관계 테이블은 null
const composed = await client.compose({ compose: "Project", targets: { ids: ["11"] }, steps: [
  { transition: "archive" },
  { create: "Log", values: { owner: { item: "owner" }, name: { item: "name" } } },   // 값은 서버가 읽은 대상 행의 경로
] });
```

```python
done = client.bundle([{"create": "Task", "values": {"project": "10", "author": "1", "title": "write", "points": 3}},
                      {"apply": "Project.archive", "target": {"ids": ["10"]}}], key="close-10")
composed = client.compose("Project", ["11"], [{"transition": "archive"},
                          {"create": "Log", "values": {"owner": {"item": "owner"}, "name": {"item": "name"}}}])
```

| 항목 | 규칙 |
|---|---|
| 요청 | `{atomic:[{apply,target,input?}\|{create,values,refs?}\|{compose,targets,steps}]}`(묶음), `{compose,targets:{ids},steps}`(조합). 생성 계약에 없는 create·필드·전이·값 출처는 타입에서 막히고 서버도 `WIRE.NOT_EXPOSED`·`WIRE.FIELD_NOT_EXPOSED`·`WIRE.STEP_NOT_ALLOWED`·`WIRE.VALUE_SOURCE_NOT_ALLOWED`로 거절한다 |
| 결과 | `{ok:true, applied:[{changed,unchanged}], created:[{resource,id}], tags}`. compose 연산이 있는 묶음은 `ops: [{kind, applied: [start,end], created: [start,end]}]`도 돌려준다. 범위의 끝은 포함하지 않는다. 같은 키 재생은 `replayed:true`와 저장된 `created`를 돌려주고 행을 다시 만들지 않는다 |
| 크기 상한 | 묶음 연산 20개, 묶음·조합이 건드리는 대상 행 1000개, 조합 단계 10개. 넘으면 `WIRE.BULK_LIMIT`. 값은 생성 계약의 `bundleLimits`에도 실린다 |
| 참조 값 | create의 Ref 값은 호출자가 읽을 수 있는 행이어야 한다(D-A17). 안 보이는 행은 없는 행과 같은 `WIRE.MISSING_TARGET`이다 |
| 타입 | TypeScript는 생성 binding의 `CreateContract`·`ComposeContract`로 값·id·`item` 출처를 검사한다. Python SDK는 정적 타입이 없고 서버가 검사한다. 성공 결과의 모양이 틀리면 둘 다 확정으로 보지 않고 같은 키로 다시 확인한다 |
| 한계 | 계약이 create·compose를 공개하지 않고 전이만 있으면 `retryPending()` 결과 타입은 전이 하나의 것 그대로다. 그 계약에서 `bundle()`을 쓰면 pending 결과를 `applied` 유무로 좁혀 읽는다. 단계의 결과 전달은 앞 create의 ID로 제한된다. `compose` 안쪽에서 `input`·`expect`를 공급할 수 없다. 공개 id 대상 일반 scalar patch-only 전이는 명시적으로 compose에 포함한 경우 targets에 같은 부분 `values`를 전달할 수 있다(PostgreSQL). 생성 TypeScript의 create 값 타입은 Url·Time 필드를 `never`로 만든다. 서버와 생성 Python 타입은 이 필드를 받으므로(서버는 Time을 ISO 8601 오프셋 포함 형식으로, Url을 NUL 없는 문자열로 검사한다) TypeScript에서는 타입 단언(`as never`) 없이는 쓸 수 없다. 이 `never`는 타입 표기일 뿐 런타임 검사가 아니다. 1.x 동안 계약 지문을 바꾸지 않으려고 그대로 두며, 고치면 해당 필드를 create에 노출한 정의의 지문이 바뀐다 |

### 앞에서 만든 행 사용

TypeScript에서는 `client.bundle((b) => { ... }, { key })`의 `b.create(resource, values)`가 만든 행의 핸들을 돌려준다. 뒤 create의 세 번째 인자에 `{ field: handle }`을 전달한다. 예를 들어 `b.create("OrderLine", values, { order })`는 앞에서 만든 Order의 ID를 `order` 필드에 넣는다. 직접 연산 배열을 구성하면 create에 `refs: { order: { created: 0 } }`를, ID를 대상으로 여는 전이에 `target: { created: 0 }`를 쓴다. 번호는 결과 `created` 배열이 아니라 0부터 시작하는 요청의 연산 위치다. 콜백 빌더는 동기적으로 끝내야 하며, 각 연산의 입력은 빌더 메서드 호출 시점에 스냅샷된다. 콜백이 끝나면 빌더는 닫힌다. 콜백 내부 `refs` 및 `target.created`에는 현재 빌더의 실제 핸들만 사용하며 전이 대상 resource도 확인한다. `refs` 필드의 대상 resource·권한·스키마 및 트랜잭션 검증은 서버가 담당한다. 숫자 참조를 직접 구성하려면 원시 `atomic` 배열을 사용한다. 생성 SDK의 성공 쓰기 응답은 중첩 output과 compose 구간 배열을 포함해 불변으로 반환된다.

Python에서는 `from aip_sdk import created`로 가져온 `created(0)`을 같은 위치에 넣을 수 있다. 두 경로 모두 앞의 공개 create만 참조하며 필드·전이의 리소스 타입과 행 가시성은 서버가 검사한다. 같은 키로 결과를 재생하면 처음에 만든 ID를 돌려준다.

`compose` 연산을 `bundle`에 넣으면 다른 apply·create와 트랜잭션을 공유한다. 조합 내부의 `item`은 해당 단계에서 읽은 현재 행을 가리키므로 같은 조합의 앞 단계가 바꾼 값도 반영한다. 이 동작은 전이 자체의 조건부 효과가 전이 시작 시점의 대상 및 값을 읽는 것과 다르다. 뒤 단계가 실패하면 앞 단계의 행 변경·효과·생성 결과도 함께 롤백된다. 조합이 만든 행에는 바깥 묶음의 `refs`, `target.created` 또는 compose `targets.created`를 연결할 수 없다. 전이에 검증된 입력을 전달하려면 묶음의 별도 apply 연산에 `input`을 넣는다.

### 로컬 compose 요청 발견 (명시적 opt-in)

`aip service catalog app.aip --wire decimal --compose-requests`는 기존 opt-in
compose TS/Python 생성기와 같은 source/constant/default/patch projection을
`aip-compose-requests/1` JSON으로 출력한다
([schema](../spec/compose-requests.schema.json)). 앱 작성 도구는 각 create 필드의
`itemSources`, `constantAllowed`, canonical wire type, `required`를 읽을 수 있다.
빈 item path는 현재 조합 행의 실제 id다. 선언된 DB 기본값이 있거나 nullable인
필드는 기존 opt-in compose sidecar에서 생략 가능하며, DB 기본값 자체를 조회하지
않는다. 명시 null과 생략은 서로 다르다.

`transitions`에는 기존 `on` 선택과 기본값 targets를 표시한다. 명시 patch
전이에는 targets 전용 `patchValues`가 있으며 `minFields: 1`과 정확한 scalar
필드 타입을 제공한다. 현재 MySQL adapter는 이 patch 단계를 명시적으로 거절한다.
`targetForms.standalone`은 ids만, `targetForms.atomicCreated`는 같은 resource의
공개 id-bearing 직접 create 선언이 있어 앞 연산 참조 후보가 될 수 있는지 나타낸다.
실제 앞 연산/리소스/ID 검증과 adapter 지원은 서버가 결정한다. 이 보고서는
standalone sidecar의 targets를 확장하지 않는다.

이 모드는 public/canonical/aggregate/write 카탈로그와 동시에 선택할 수 없으며
정의만 읽는다. 명시 요청의 현재 sidecar 지원 범위 밖의 구조화 값은 거절한다.
인가·실행·adapter·배포 상태를 검사하지 않으며 호출 허용 목록을 생성하지 않는다.

### 앞에서 만든 행을 대상으로 한 묶음 내부 조합

원시 `atomic` 배열 내부의 compose 대상은 기존 명시 ID 배열 또는 같은 resource의 앞 직접 create 연산을 가리키는 `targets: { created: 0 }`를 사용할 수 있다. 번호는 기존 `target.created`와 같은 **요청 연산 위치**다. 한 번의 요청으로 create → 조합 전이/부분 수정/내부 create를 적용할 수 있으므로 새 행 ID를 받으려고 별도 쓰기를 먼저 전송할 필요가 없다.

```ts
const done = await client.bundle(b => {
  const tray = b.create("Tray", { label: "draft", published: false });
  b.compose({ compose: "Tray", targets: tray, steps: [
    { transition: "relabel", values: { label: "ready" } },
    { transition: "publish" },
  ] });
}, { key: "create-and-publish" });
```

```python
from aip_sdk import created
done = client.bundle([
    {"create": "Tray", "values": {"label": "draft", "published": False}},
    {"compose": "Tray", "targets": created(0), "steps": [
        {"transition": "relabel", "values": {"label": "ready"}},
        {"transition": "publish"},
    ]},
], key="create-and-publish")
```

기존 빌더의 핸들은 그 빌더의 실제 앞 직접 create만, 그리고 같은 resource만 가리킬 수 있다. raw 숫자 참조는 기존 서버가 같은 조건을 검사한다. standalone `client.compose`와 직접 서버 compose 요청은 기존 명시 ID 배열 전용이다. 조합 내부 create의 결과·id 없는 행·뒤 연산·다른 resource는 대상 참조가 아니며, 명시 IDs와 created를 함께 보낼 수 없다. 결과에서 직접 생성 행의 실제 ID와 각 대상 전이의 singleton 행 결과가 일치해야 하고 조합 create 단계의 결과 수는 하나다. 기존 `ops` 구간, 전체 원자성, 권한/범위/필수값 검증, 실패 및 같은 key의 미확정 결과 복구를 유지한다. 이 새 형태에는 성공한 id-bearing 직접 create가 필요하므로 null prior receipt를 정상 성공으로 해석하지 않는다.

## 계약 헤더와 실패 응답

생성 TypeScript binding과 Python SDK는 계약을 사용하는 요청에 `x-aip-contract`를 보낸다. `/read`, `/apply`, `/status`에서 헤더가 없으면 `WIRE.CONTRACT_REQUIRED`, 서버 지문과 다르면 `WIRE.CONTRACT_MISMATCH`다. 인증 검사가 먼저 실행된다. 직접 HTTP를 호출하는 클라이언트는 `/capabilities`에서 배포된 지문을 얻어 헤더에 넣는다. 지문을 고정한 클라이언트는 배포가 바뀌면 binding을 다시 생성해야 한다.

SDK는 전송 전 nonfinite JSON 숫자와 잘못된 Unicode를 거부하고, 응답 JSON의 NaN/Infinity 및 부동소수점 범위를 넘는 지수 표기를 `CLIENT.PROTOCOL_ERROR`로 처리한다. Python은 원본 요청의 비문자 객체 키·tuple·순환도 JSON으로 조용히 변환하지 않는다. TypeScript의 선택 객체 필드 `undefined` 생략은 기존대로 유지하되 배열의 빈 원소·`undefined`, 사용자 정의 getter·`toJSON`, 비 JSON 객체는 저수준 요청 및 관리 payload snapshot에서 거부한다. Python은 native `dict`·`list`·`str` 키를 요구하며 직렬화 동작을 재정의하는 subclass도 거부한다. 일반 JSON 객체와 배열을 사용한다. 단, `bundle(operations)` 및 `compose(resource, ids, steps)`의 최외곽 연산·ID·단계 목록은 기존 편의 기능으로 native `tuple`도 허용한다(JSON 배열로 변환). 그 안의 중첩 값은 native JSON이어야 하며, subclass·문자열·mapping·임의 iterable을 목록으로 변환하지 않는다. 생성 extension/operation/writeExtension 및 durable enqueue도 원본 입력의 JSON 데이터 속성을 검사하고 검증한 스냅샷을 사용한다. report/aggregate와 읽기 구독은 인증 전에 요청 snapshot을 확정한다. 생성 sync extension/operation의 검증된 중첩 JSON 결과는 런타임에서도 재귀적으로 freeze된다. 사용자 주입 Job transport의 event payload도 JSON 데이터인지 검사한다. AbortSignal을 포함하는 watch options와 명시적 builder callback은 일반 JSON payload와 구분한다. TypeScript watch는 생성 시점의 일반 데이터 속성 및 기존 AbortSignal 참조를 고정하고, 사용자 정의 accessor나 비정상 옵션 객체는 첫 next()에서 WIRE.BAD_VALUE로 거부한다. Signal 자체는 취소를 전달하는 살아 있는 참조이며 JSON으로 복제하지 않는다. Python의 공개 validate_operation_output도 입력 객체와 descriptor가 native JSON 데이터인지 확인한 뒤 검사하므로 dict/list subclass의 직렬화 콜백을 실행하지 않는다. Python read/create/write_extension도 원본 JSON 검증 전에 사용자 객체의 deepcopy를 실행하지 않는다. read는 인증·discovery 전에 JSON 스냅샷을 확정하며 create/write_extension은 공통 apply 스냅샷을 재사용한다. 사용자 주입 transport의 잘못된 응답 tuple은 CLIENT.PROTOCOL_ERROR이고, /apply에서는 기존 key가 미확정으로 유지된다. 잘못된 HTTP 응답을 거부할 때 TypeScript transport는 body 취소를 요청하지만 사용자 주입 stream의 취소 Promise가 끝날 때까지 호출을 붙잡지 않는다. Python discovery에서 `operations`가 생략된 레거시 응답은 허용하지만 명시된 catalog의 잘못된 모양·lifetime은 거부하며 검증 성공 후에만 지문과 Id wire를 반영한다. 두 SDK의 순수 operation 성공 응답에는 `output`이 반드시 있어야 한다(명시적 null과 누락은 다르다). 잘못된 JSON 쓰기 응답은 확정 실패가 아니므로 기존 key 복구 규칙을 따른다.

JSON 실패 본문은 `requestId`와 `retry`를 싣는다. `requestId`는 응답 헤더 `x-request-id`와 같으며, 운영자는 같은 ID의 요청 로그를 찾는다. 성공 본문에는 이 두 필드를 추가하지 않는다. 확정된 `/read` 거부는 TypeScript와 Python SDK에서 코드가 포함된 예외로 전달되지만, 확정된 `/apply` 거부는 두 SDK 모두 `{ok: false, code: "WIRE...", ...}` 결과 객체로 반환한다. `WIRE.COMMIT_UNKNOWN` 같은 쓰기 결과 미확정은 `WriteUnsettled`로 전달되며, 거부 결과와 구분한다. TypeScript 오류와 실패 결과, Python 예외와 실패 결과는 서버의 재시도 지침을 보존한다. Python 예외의 요청 ID 속성은 `request_id`다.

| `retry` | 호출자가 할 일 |
|---|---|
| `never` | 입력·설정·계약을 고친 뒤 다시 호출한다 |
| `later` | 잠시 기다린 뒤 같은 요청을 보낸다. 쓰기는 같은 멱등 키를 유지한다 |
| `check-first` | 실제 효과나 저장된 결과를 확인한다. 미확정 쓰기는 새 키를 발급하지 않고 같은 키로 결과를 다시 확인한다 |
| `reauthenticate` | 유효한 토큰을 얻어 다시 호출한다 |

`WriteUnsettled`에는 마지막 서버 응답의 요청 ID와 재시도 지침이 남는다. 네트워크 오류만 있었으면 이 정보가 없을 수 있다. 재시도 지침은 커밋 여부를 보증하지 않는다. SDK의 멱등 키·미확정 상태 관리가 계속 적용된다. SDK는 목록 밖의 `retry`를 노출하지 않으며, 본문에 유효한 요청 ID가 없을 때는 응답 헤더의 8~64자 안전 문자(`A-Za-z0-9._-`) 값을 사용한다.

TypeScript의 `discardPending(key)`는 해당 키의 모든 전송 시도가 종료된 뒤에만 미확정 기록을 버릴 수 있다. 현재 또는 이전 세션 세대에서 아직 시도가 진행 중이면 `false`를 돌려주고 캐시 차단과 복구 기록을 유지한다. 일괄 `retryPending()`이 기다리는 동안 이미 확정되거나 폐기된 기록은 재전송하지 않는다. 폐기는 서버의 롤백 증거가 아니므로 실행되지 않았음을 별도로 확인한 경우에만 사용한다.

근거 테스트: `spikes/spike-v6-transport/tests/error_body.rs`, `tests/v13_headers.rs`, `client/request-id.test.ts`, `product/tests/python_sdk_test.py`.

## SDK 없이 HTTP로 직접 호출하기 (wire 요약)

SDK를 쓰지 않는 언어에서도 호출할 수 있다. 서버는 JSON POST만 받고, SDK가 하는 일은 이 요약과 같은 요청을 만드는 것이다. 전체 오류 코드는 [`spec/wire-errors.md`](../spec/wire-errors.md)에 있다.

공통 헤더: `authorization: Bearer <access token>`(익명 호출은 생략), `content-type: application/json`, `x-aip-contract: <계약 지문>`. 지문은 `aip service gen`이 만든 binding의 `contractFingerprint`(소문자 16진수 64자리)이거나 `POST /capabilities`(본문 `{}`)의 응답에서 얻는다.

| 경로 | 본문 | 용도 |
| --- | --- | --- |
| `POST /read` | `{"query":{"read":"Event","select":["id","title"]}}` | 읽기. 응답 `{"ok":true,"rows":[...]}` |
| `POST /apply` | `{"key":"<멱등 key>","request":{"apply":"Event.mark","target":{"ids":["11"]}}}` | 전이, create, 묶음. 같은 `key` 재전송은 `"replayed":true` |
| `POST /apply` | `{"key":"...","request":{"extension":"Event.confirm","input":{...}}}` | 쓰기 확장 호출 |
| `POST /extension` | `{"extension":"Event.stats","input":{...}}` | 읽기 확장 호출 |
| `POST /operation` | `{"operation":"textLength","input":{...}}` | resource 없는 동기 operation |
| `POST /status` | 쓰기 때 보낸 `{"key":"...","request":{...}}` 그대로 | 응답을 잃은 쓰기의 결과 확인 |
| `POST /capabilities` | `{}` | 계약 지문과 공개 operation 목록. 검증된 세션이 필요하며, 서명이 맞아도 `principal bind`하지 않은 사용자는 다른 경로와 같이 `WIRE.UNAUTHENTICATED`다 |
| `GET /health`, `GET /ready` | 없음 | 살아 있음, 정의·DB 검사 통과 |

실패 본문은 `{"ok":false,"code":"WIRE...","retry":"never|later|check-first|reauthenticate","requestId":"..."}`다. 위 "계약 헤더와 실패 응답"의 `retry` 표대로 처리한다. 첫 호출 예제는 [시작 가이드](GETTING-STARTED.md#4-서버-시작과-호출)의 curl이다.

## TypeScript SDK를 처음 받는 방법

registry에 게시되기 전에는 `npm install @aip/sdk`가 동작하지 않는다(게시 여부는 릴리스 노트가 말한다). 방법은 두 가지다.

- **릴리스 묶음.** 같은 Release의 `aip-sdk-<version>.tgz`를 `npm install --offline ./aip-sdk-<version>.tgz`로 설치한다. 릴리스 아카이브(`aip-<version>-<target>.tar.gz`)에는 SDK가 없고 Release에 따로 있다.
- **저장소 checkout.** tarball은 저장소에 커밋되어 있지 않고 빌드해서 만든다. 저장소 루트에서 `npm ci --prefix product/sdk-toolchain --ignore-scripts --no-audit --no-fund`로 빌드 도구를 설치한 뒤, `node product/tools/package.mjs --out ./artifact`가 `./artifact/sdk/aip-sdk-<version>.tgz`를 만든다(`--out`은 새 디렉터리여야 한다). SDK만 필요하면 `node product/tools/build-sdk.mjs --out <새 디렉터리>`가 package 디렉터리를 만들고 그 안에서 `npm pack`을 실행한다. `product/sdk/`는 진입점 소스이고 그 자체로는 설치하지 못한다. 자세한 순서는 [시작 가이드](GETTING-STARTED.md#준비)와 [설치 안내](INSTALL.md#typescript-sdk)에 있다.

## durable Job, file, event API

`operation job`이 생성 binding에 있으면 `connect` 결과가 `jobs`, `files`, `events`를 제공한다. API 호출 예시와 제한, 오류 경계는 [관리형 durable execution](MANAGED-EXECUTION.md)을 따른다.

```ts
if (!client.jobs || !client.files || !client.events) throw new Error("durable binding이 필요합니다");
const receipt = await client.jobs.enqueue("report", input, { key: "report-42" });
const status = await client.jobs.status(receipt.id);
// workflow의 wait step을 풀 때: key는 필수이며 재시도하는 호출자가 직접 정한다. 응답 `replayed`는 같은 key·payload의 재전송이다.
await client.jobs.signal(receipt.id, "approve", { approved: true }, { key: "approve-42" });
if (status.error) console.error(status.error);
if (status.status === "SUCCEEDED") {
  const output = await client.jobs.result(receipt.id, "report");
}
const stored = await client.files.put("reports", "report.txt", bytes, "text/plain");
const file = await client.files.get(stored.id);
for await (const event of client.events.watch("notifications", { after: "0", signal })) {
  consume(event.cursor, event.payload);
}
```

SDK surface에는 `jobs.enqueue/status/cancel/signal/result`, `files.put/get/delete`, `events.read/watch`가 있다. `watch`는 polling async iterator이며 SSE가 아니다. TypeScript/Python 모두 일시적 조회 장애는 동일한 커서에서 최대 5회 재시도하며, polling 간격을 기준으로 지수 backoff(최대 5초)를 적용한다. `WIRE.CURSOR_EXPIRED`·권한·계약 오류는 자동 복구하지 않는다. 시작된 watch는 세션 교체 시 남은 페이지를 버리고 종료한다. 다시 열 때에는 호출자가 마지막으로 처리한 커서를 명시한다. TypeScript는 대기 중 세션 교체에도 즉시 깨어나며, Python의 동기 iterator는 다음 반복 또는 진행 중인 동기 호출/대기 종료 시 검사한다. TS·Python REST event cursor는 opaque token으로 유지한다. 한 페이지 안에서 시작 cursor 재사용·중복 event cursor·비어 있지 않은 페이지의 시작 또는 중간 cursor로 되감기는 응답은 `CLIENT.PROTOCOL_ERROR`로 거부하며, 페이지를 부분 전달하거나 자동 재시도하지 않는다. 마지막 event cursor와 별개인 정상 page token 및 빈 페이지의 cursor 갱신은 허용한다. 이는 페이지 내부의 equality 검사이며 임의 opaque token의 전역 순서 또는 exactly-once 전달을 보장하지 않는다. TypeScript의 실험적 `consumeEventWebSocket`은 기존 event WebSocket wire와 명시적 `reconnect` 정책을 사용한다. 기존 단일 연결 helper와 polling 기본 동작은 바뀌지 않는다. 전체 최대 1~5회, 50~5000ms 지수 backoff를 적용하며, 성공한 마지막 소비 cursor만 재사용한다. 비동기 소비 결과 불확정 시 자동 재연결하지 않는다. `WIRE.CURSOR_EXPIRED` 및 권한·만료·계약·배포·프로토콜 오류는 typed terminal error(`code`, `lastCursor`)로 끝나며 0/latest fallback이 없다. 앱이 명시적으로 상태를 재조회하고 일관성 있는 새 checkpoint를 확정해야 한다. query digest는 이 API에 사용할 수 없다. 호출자의 세션 교체는 signal 취소·새 연결로 처리해야 한다. 실제 TCP 합성 peer 및 mock 검증이며 worker-enabled server 실증은 별도다. Python의 별도 실험적 `client.events.consume_websocket`은 기존 동일 event wire 및 명시적으로 주입한 `ReadWebSocketFactory`, `EventReconnectPolicy`로 bounded reconnect를 제공한다. 현재 session generation/actor/원래 token lifetime, 성공한 동기 소비 checkpoint만 유지하며 callback 실패 또는 awaitable은 terminal 처리한다. adapter는 retryable transport loss만 OSError, 정상/going-away만 None, 다른 closure는 typed AipError로 분류해야 한다. `EventResumeError`의 code/last_cursor로 terminal refusal을 받고 expired cursor 자동 reset은 없다. 기존 polling·query fresh snapshot과 기본 stdlib 패키지는 변경되지 않는다. worker가 켜진 실제 서비스를 상대로 한 통합 시험(`event_resume.rs`)이 TypeScript·Python 모두 재연결, 보존 범위 만료, 폐기를 검증한다. 만료 뒤에는 `events.head(stream)`으로 현재 head를 읽고 상태를 다시 조회한 뒤 그 cursor부터 재구독한다(TypeScript·Python 공통, 소비는 멱등이어야 한다). 파일 ID는 두 SDK에서 동일하게 최대 512 UTF-16 단위의 유효한 Unicode scalar text(NUL 제외)로 제한한다. TS upload receipt는 전송 직전의 byte length와 대조한다. 앱 SDK는 outbound HTTP broker를 직접 노출하지 않는다. 등록 endpoint 호출은 서버 worker의 `ctx.http.call(name,input,key)`만 가능하다.

### 실시간 읽기 구독 (TypeScript)

```ts
const controller = new AbortController();
try {
  for await (const update of client.subscribeRead({ read: "Order", select: ["id", "paid"] }, controller.signal)) {
    render(update.rows); // snapshot과 changed 모두 전체 결과로 교체
  }
} finally {
  controller.abort();
}
```

생성 binding에서 `read`와 같은 선택 필드·정렬·필터·페이지 타입 및 row descriptor를 재사용한다. 예시는 `Order`가 선언된 앱을 가정한다. 구독 결과는 일반 read cache에 넣지 않는다. 종료 후 재호출은 새 snapshot이며 event cursor를 이어받지 않는다. 호출자가 화면 해제 시 signal을 취소하고 재연결 여부를 결정한다. 세션 교체는 이전 연결을 취소한다. 권한·배포 오류는 예외로 전달한다. 이미 열린 구독에서 닫히며 오는 오류 이벤트에는 코드만 있을 수 있으므로 retry 값은 생략될 수 있다. 새 구독을 시작할 때의 HTTP 거절은 기존 응답의 retry 지침을 유지한다. SSE의 기존 line 64 KiB/event 256 KiB 파서 상한은 유지한다(큰 단일 JSON 행 결과는 제한에 걸릴 수 있다). 자동 retry는 제공하지 않는다. TypeScript에는 기존 query WebSocket 경로를 사용하는 실험적 생성 SDK helper `subscribeReadWebSocket(query, { signal })`도 있다. 전체 snapshot/changed, 동일한 생성 row descriptor, 현재 세션·캐시 fence, 새 연결에서 새 snapshot(이벤트 cursor 없음)을 사용한다. 인증은 서버의 기존 첫 auth frame으로 수행하며 새 wire를 추가하지 않는다. WebSocket 원본이나 임의 메시지 송신을 노출하지 않는다. 실제 고정 서버 PostgreSQL17.12·Node24 native WebSocket 및 별도 Origin 설정을 사용한 loopback 검증과 브라우저형 mock 검증을 확인했다; 최신 전체 서버 재빌드, 실제 브라우저 실행 및 정식 지원 판정은 별도다. Python에는 기본 stdlib SDK를 유지한 채 명시적 동기 `ReadWebSocketFactory` adapter를 주입하는 실험적 `subscribe_read_websocket(query, origin=..., socket_factory=..., validate_rows=...)` helper가 있다. adapter가 요청 URL/Origin을 보존하고 리디렉션을 거부하며 TLS 검증·할당 전 256 KiB 메시지 상한과 유한 I/O timeout을 보장해야 한다. SDK는 bearer를 factory에 넘기지 않고 기존 첫 auth frame에만 전달하며, 동일한 고정 지문·명시적 validator·세대·만료·권한·배포 fence, 전체 snapshot/changed, fresh reconnect만 제공한다. 사전 설치된 테스트 전용 adapter를 사용한 고정 서버 PostgreSQL17.12 실제 검증 근거가 있다. 기본 websocket 전송 제공/의존성이나 정식 지원 확장은 아니다. Python에는 기존 SSE route를 사용하는 실험적 동기 `subscribe_read(query, validate_rows=..., cancelled=...)` helper가 있다. 생성 row descriptor 대신 호출자의 명시적 validator(정확히 True 반환), 명시적으로 고정한 계약 지문 및 기본 HTTP transport가 필요하다. 동기 I/O 전후에 취소·세션 세대 변경을 검사하고, iterator.close()로 연결을 닫는다. 재호출은 새 snapshot이며 자동 retry/cursor resume은 하지 않는다. 상세 예시는 [Python SDK README](python/README.md)를 보라. Python loopback wire·portable 회귀와 고정된 기존 서버 후보의 실제 PostgreSQL17.12 서명 bearer 구독·만료·폐기·배포 변경 증거가 있다. 최신 전체 서버 재빌드 및 정식 지원 판정은 별도다.

`JobReceipt.rejection`(Python은 `run["rejection"]`)은 `{appCode, message}`다. 확장이 `ctx.reject`로 끝낸 job의 `FAILED` 응답(`error`가 `WIRE.EXTENSION_REJECTED`)에만, 결과 보관 기간 안에서만 있다. 다른 실패나 한도를 벗어난 값은 사유 없이 오거나(서버) `CLIENT.PROTOCOL_ERROR`다(SDK가 받은 값을 다시 검사한다). TypeScript 타입은 `JobRejection`, 생성된 Python 모듈은 `JobRejection` TypedDict다. `JobReceipt.error`는 선택 필드다. 실행 중 cancel은 우선 `CANCEL_REQUESTED`이며, unresolved HTTP effect가 남으면 `FAILED`와 `WIRE.CANCELLATION_UNCONFIRMED`로 표시한다. status 응답에 `WIRE.EFFECT_UNKNOWN`이 있으면 외부 provider 처리 여부가 불확실한 상태다. 현재 owner ACL과 권한 변경의 효과는 [managed execution 경계](MANAGED-EXECUTION.md)에 설명했다.

`JobReceipt.compensation`(Python은 `run["compensation"]`)은 끝난 `FAILED`·`CANCELLED` workflow가 보상(saga compensation)을 선언했을 때 그 owner에게만 오는 선택 필드다. `state`(`RUNNING`·`HALTED`·`COMPLETED`), 멈췄다면 `reason`(`UNKNOWN`·`FAILED`·`HELD`)과 `code`(`WIRE.EFFECT_UNKNOWN`·`WIRE.COMPENSATION_FAILED`·`WIRE.UNAUTHENTICATED`), 실행 순서의 `steps`(`step`, `state`, `job`, 그리고 `FAILED`의 `error`·`UNKNOWN`의 `unknown`·`SKIPPED`의 `reason`)를 준다. 코드와 id만 오며 workflow 자신의 `status`·`error`는 보상이 없을 때와 같다. 없는 서버·없는 run은 필드가 없다. 모르는 키·상태·조합은 `CLIENT.PROTOCOL_ERROR`다. `wait`는 부모가 끝나면 돌아오므로 보상 진행은 `status`로 읽는다. TypeScript 타입은 `JobCompensation`·`JobCompensationStep`, Python은 같은 이름의 TypedDict다. 동작과 운영자 조치는 [MANAGED-EXECUTION](MANAGED-EXECUTION.md#실패-후-보상saga-compensation).

## 스트리밍 operation (`client.stream`)

`operation stream`은 호출자에게 타입이 있는 chunk를 순서대로 보내고, 마지막에 선언한 `output`을 담은 종료 frame 하나(`done`) 또는 `error` frame 하나로 끝나는 operation이다. wire는 `POST /operation/stream`(SSE)이고 PostgreSQL 어댑터 전용이다. MySQL 어댑터에서는 `WIRE.ADAPTER_UNSUPPORTED`이며 capability catalog의 `available`이 `false`다. 선언은 `.aip`, `.e.ts`, `.e.py`, `.h.ts`, `.h.py`에서 같은 fact가 된다(`chunk { … }`, `maxChunks`, `maxBytes`, `deadline` 최대 10분).

```ts
const reply = client.stream("answer", { prompt: "안녕" }, { signal });
for await (const chunk of reply) render(chunk.text); // chunk는 선언한 chunk 타입
const done = await reply.result;                      // 선언한 output, 종료 frame이 있어야 resolve
reply.cancel();                                       // 일찍 나가거나 abort하면 서버가 worker를 중단한다
```

```python
stream = client.stream("answer", {"prompt": "안녕"})  # 동기. 비동기는 client.astream, 생성 binding은 stream_answer/astream_answer
for chunk in stream:
    render(chunk["text"])
output = stream.result                                # 종료 frame 전에 읽으면 CLIENT.STREAM_UNFINISHED
```

SDK는 seq 순서, `maxChunks`, chunk와 output 타입, 계약 지문을 검사한다. 종료 frame 없이 연결이 끝나면 `CLIENT.STREAM_TRUNCATED`다. `operation()`에 stream 이름을 주면 `CLIENT.STREAM_ONLY`, `stream()`에 일반 operation을 주면 `CLIENT.NOT_STREAM`이다. 자세한 서버 계약과 outbound stream, model 호출은 [관리형 실행](MANAGED-EXECUTION.md#스트리밍-operation-outbound-stream-model-호출)을 본다.

## 선언 카탈로그 (`fetchDeclarations`, `declarations()`)

배포된 서비스가 호출자에게 선언한 것(이름·타입·범위·budget·수명·workflow 모양·사용 기능)을 코드로 읽는다. 타입이 있는 `connect` 클라이언트는 `/capabilities`를 부르지 않으므로 TypeScript는 별도 함수다.

```ts
import { fetchDeclarations } from "@aip/sdk";
const { declarations, runtime, contractFingerprint } = await fetchDeclarations(base, token, { contractFingerprint: contract.fingerprint });
declarations.operations.ask.lifetime; // "stream"
```

```python
info = client.declarations()   # {"contractFingerprint", "idWire", "declarations", "runtime"?}
```

두 SDK는 공개 선언의 최상위와 resource·operation·workflow·scalar 등 하위 구조를 [공개 선언 JSON Schema](../spec/public-declarations.schema.json)의 규칙으로 검사하며, 검사에 실패한 응답을 통째로 거절한다(`CLIENT.PROTOCOL_ERROR`). 스키마가 명시하지 않은 하위 제약이나 실제 권한까지 검증하는 것은 아니다. 두 SDK에 내장한 스키마는 원본에서 생성하며 `node tools/sync-public-declaration-schema.mjs`가 불일치를 검사한다. 고정한 지문과 다르면 `WIRE.CONTRACT_MISMATCH`다. 반환값은 TypeScript에서 deep freeze, Python에서 복사본이다. 선언은 권한이 아니며 호출 때 인가한다. 자세한 내용은 [DEVELOPER-WORKFLOW](DEVELOPER-WORKFLOW.md)와 [FEATURE-CATALOG](FEATURE-CATALOG.md).

## Python 호출 SDK

`target: {where: [...]}`로 실행하는 전이의 `eq` 값은 nullable 컬럼이라도 SQL NULL이 아닌 scalar를 넣는다(기존 서버 거부 계약 유지). Python 생성 타입의 잘못된 `Optional` 표기를 수정했으므로 `service gen --lang python`으로 binding을 다시 생성한다. 읽기에서 선언된 `isNull`, nullable create/patch의 `None`, 공개 계약 지문과 wire는 변경하지 않는다. JSON `null`의 기존 별도 의미도 변경하지 않는다.

`product/python/aip_sdk`는 Python 백엔드·배치·AI agent가 AIP 서비스를 호출하는 공식 SDK다. 표준 라이브러리만 쓰며 Python 3.9 이상에서 동작한다. 서버 쪽 Python 확장(worker의 `ctx`)과는 다른 패키지이고 요구 버전도 다르다(Python worker는 3.11 이상, [Python 요구](INSTALL.md#python-요구)).

```python
from aip_sdk import AipError, WriteUnsettled, connect

# 생성 binding의 `export const contractFingerprint = "..."` 값을 고정하면 배포가 바뀐 것을 감지한다.
client = connect("https://api.example.com", access_token, contract_fingerprint)
identity = client.session()  # {"actorId": "..."}; verified by the AIP server, not inferred from token claims
rows = client.read({"read": "Event", "select": ["id", "checked"]})
try:
    result = client.apply({"apply": "Event.mark", "target": {"ids": ["11"]}}, key="mark-11")
except WriteUnsettled as pending:
    client.retry_pending()  # 같은 key와 본문으로 다시 확정
length = client.operation("textLength", {"text": "가😀A"})["length"]
job = client.jobs.enqueue("report", {"text": "hello"}, key="report-42")
run = client.jobs.wait(job["id"])
client.jobs.signal(job["id"], "approve", {"approved": True}, key="approve-42")  # workflow wait step
```

익명 클라이언트는 토큰에 `None`을 준다. 빈 문자열은 `CLIENT.INVALID_TOKEN`으로 거절된다("익명 호출과 빈 토큰" 절).

`session()` validates the access token through `/session` and returns the already bound AIP actor id. An anonymous client returns `{"actorId": null}`. It never creates or binds an actor; resource reads and writes still pass through normal server authorization.

The official TypeScript SDK exposes the same `client.session()` identity lookup and returns `{ actorId: string | null }`. The remembered identity is not proof of current authorization. Use `await client.checkSession()` (TypeScript) or `client.check_session()` (Python) for a fresh server observation `{actorId, remainingMs}`; it never renews a token or rebinds an actor. TypeScript bounds cache entries by the observed session lifetime and invalidates cached reads when a fresh check starts; a failed check leaves caching disabled until a successful check or renewal. If a fresh observation reports a different actor, both SDKs advance the session generation, fence subsequent data dispatch and preserve uncertain write keys until a successful check of the original identity or same-actor renewal. Old TypeScript subscriptions are cancelled; read results from the previous generation are discarded. In Python, a receipt after same-actor renewal can still settle the original write, but a receipt across an observed actor change cannot. The server still authorizes each network call; an early revocation is not automatically pushed to the SDK. Python automatic write retries stay within the dispatch session generation; after renewal interrupts an uncertain write, explicitly recover the same pending key.

| 기능 | TypeScript SDK와의 관계 |
|---|---|
| 계약 지문 | 고정한 지문을 `x-aip-contract`로 보내고 응답 지문과 비교한다. 지문을 주지 않으면 `/capabilities`가 알려 준 값을 쓴다. 미확정 쓰기가 남아 있으면 명시적 재탐색도 다른 지문을 채택하지 못한다. 쓰기가 없을 때 새 지문을 채택할 수 있으므로 생성 binding은 고정 지문을 권장한다 |
| HTTP 응답 상한 | 기본 Python HTTP transport는 TypeScript와 같은 32MiB 응답 상한과 JSON media type 검사를 적용한다. 호출자가 주입한 transport는 자체 전송 제한을 책임진다. |
| 쓰기 복구 | 통신 실패·`WIRE.COMMIT_UNKNOWN`·`WIRE.INTERNAL`이면 같은 key·같은 본문으로 다시 보낸다. 재시도에서 실행 전 거부를 받으면 확정으로 보지 않고 `WriteUnsettled`를 던진다. 같은 key에 다른 본문은 `WIRE.IDEMPOTENCY_MISMATCH` |
| HTTP 상태와 응답 정합성 | 기본 TypeScript fetch/Python urllib 전송은 HTTP 오류 상태의 `ok:true` 응답을 성공으로 수락하지 않고 `CLIENT.PROTOCOL_ERROR`로 거절한다. 실제 `ok:false` 오류와 기존 retry 지침은 유지한다. 모순된 성공 응답은 쓰기를 확정하지 않으며 기존 동일 key·본문 복구를 따른다. Python 주입 transport는 기존 본문 기반 계약을 유지한다. |
| 세션 교체 | `replace_session(token)`은 같은 principal일 때만 바꾸고 미확정 쓰기를 다시 확정한다. 다른 사용자면 `ScopeConflict` |
| 쓰기 확장·create | `client.write_extension(name, input, key=...)`, `client.create(resource, values, key=...)`. TypeScript의 `writeExtension`·`bundle`과 같은 키 복구를 쓴다. 업무 거절은 `extension_rejection(result)`로 읽는다. 위 "쓰기 확장과 create 호출, 업무 거절" 절 |
| 관리 API | `jobs.enqueue/status/result/cancel/signal/wait`(TypeScript의 `jobs.wait(id, {timeoutMs, intervalMs, signal})`는 밀리초, Python은 초), `files.put/get/delete`, `events.read/watch`, `objects.*`, `messages.*`, `rag.*`(응답 키는 TypeScript와 같은 camelCase), `extension(name, input)`, `aggregate`·`aggregate_decimal`, `status(request, key)`, `discard_pending(key)`. enqueue/result는 operation capability를 발견하여 구조화 입력과 알려진 결과 descriptor를 검사한다. 구형 catalog의 descriptor 생략은 기존 서버 판정에 맡긴다. discovery 요청 이후에는 status/cancel/wait도 실패한 catalog 갱신 또는 세션 갱신 뒤 새 capability를 확인하고 응답을 검증한다. 고정 fingerprint로 시작해 discovery를 한 번도 요청하지 않은 기존 호출의 untyped receipt 호환은 유지한다. SSE·WebSocket helper는 없다 |
| 타입 | `service gen --lang python`은 read Row/ReadResult/Query, apply 입력·결과·helper, create 값·결과·helper, upsert 입력·결과·helper, 쓰기 확장 입력·출력·결과·helper, operation 입력·출력·helper, `job_result_<operation>`을 생성하고 `JobState`·`JobRun`·`JobRejection`·`WriteFailure`는 `aip_sdk`에서 다시 내보낸다. 현재 설치 wheel을 사용한 생성 module 및 SDK 소스의 `mypy --strict`는 통과하고, 잘못된 호출은 각각의 줄에서 거부한다(`product/tests/python-type-rejection.test.mjs`). 다만 필수 pyright 1.1.414 strict 검증은 기존 생성 binding이 SDK 내부 helper를 import하는 `reportPrivateUsage` 진단으로 4건 FAIL이다. 해당 검증은 그대로 유지하며 이 제한을 해결하지 않은 상태에서 완전한 pyright 지원을 주장하지 않는다([현재 실제 검증 근거](../plan-docs/1.0-product-standard/evidence/SDK-strict-installed-python-2026-12-31.md)). 생성 `read_<resource>`는 돌려받은 행을 타입에 싣기 전에 `aip_sdk.validate_read_rows`로 검사한다(TypeScript 클라이언트의 `validateReadRows`와 같은 규칙: 행의 키가 `select`와 정확히 같고, 각 값이 descriptor의 타입·범위·null 허용·Id wire에 맞고, 관계는 to-one이면 `None` 또는 레코드 하나, to-many이면 `limit` 이하의 목록). 어긋나면 값을 싣지 않은 `CLIENT.PROTOCOL_ERROR`다. Row의 모든 키는 선택 사항이다: 어떤 필드를 고르는지는 호출자의 `select`가 정하고 Python 타입은 그것을 추론하지 못하므로 `row.get("label")`처럼 읽는다(TypeScript는 `select` 리터럴로 추론한다). 관계 키는 N:1이면 `None`(대상 행이 가려짐), 1:N이면 목록이다. Decimal과 Int64는 정확한 문자열이고 Python `float`로 바꾸지 않는다. Python 3.9와 3.10에서 정적 검사기는 `NotRequired`를 `typing_extensions`에서 읽는다(검사기가 번들 stub을 쓰며 런타임에는 필요 없다). `Client`의 요청 인자는 `Mapping`이라 생성한 TypedDict를 그대로 넘긴다(런타임은 plain `dict`만 받는다). 일반 `Client.operation()`은 동적 API다. 생성된 `call_*`와 capability를 발견한 동적 `Client.operation()`은 공통 scalar descriptor로 반환 객체의 키·타입·범위를 검사한 뒤 TypedDict 또는 dict로 돌려준다. nullable 출력도 키가 있고 값이 None이다. 계약 불일치는 `CLIENT.PROTOCOL_ERROR`이며 값 자체는 오류에 싣지 않는다 |
| 캐시 | read 캐시가 없다 |

저장된 `Int` 필드의 조회 결과는 기존 signed 64-bit 정수 영역을 따른다. 생성 Python `read_<resource>` 및 window의 실제 저장 필드 projection은 정수형 `int` 그대로 반환하고, 선언된 Int 범위와 null 허용 여부를 검증한다. TypeScript의 typed read/window는 JavaScript 안전 정수 범위(±(2^53−1)) 밖의 값을 반올림하지 않고 `CLIENT.PROTOCOL_ERROR`로 거부한다(`DEF.ADVISORY_INT_JS_PRECISION`). Id wire, 집계·계산 window 결과, operation·worker·쓰기 입력의 기존 값 계약은 변하지 않는다. 이는 신규 저장 Int64 타입이나 신규 wire 형식의 도입이 아니다. 이 검증 경계를 사용하려면 같은 릴리스 CLI로 Python binding을 다시 생성한다(계약 지문은 유지된다).

저장 `Int`·`Text`의 선언 범위는 생성 TS/Python의 일반 read 및 선택된 window 저장 필드에서도 확인한다. Text 길이는 Unicode code point 수를 기준으로 하며 nullable 필드의 null은 유지한다. TS는 기존 안전 정수 영역 내에서 선언된 Int 범위와의 교집합만 허용한다. 기존 외부 DB를 채택할 때 원본 값을 수정하지 않으므로 선언 범위를 벗어난 데이터가 실제로 남아 있으면 동적 조회는 이를 그대로 반환할 수 있지만 생성 typed 조회는 `CLIENT.PROTOCOL_ERROR`로 거부한다. 같은 릴리스 CLI로 binding을 다시 생성해야 이 검증이 적용된다. 공개 `readDescriptors`와 계약 지문, operation/집계 값 계약, DB 및 API 동작은 유지된다.

### TypeScript와 Python 동등성 표 (OPS-06)

두 SDK의 공개 이름은 `product/tests/sdk-parity-matrix.json`의 행 하나에 정확히 하나씩 대응하며, `sdk-parity-matrix.test.mjs`가 두 SDK 코드에서 공개 표면을 직접 추출해 비교한다(새 공개 API에 행이 없으면 실패한다). 상태는 다섯 가지다. `wire-parity`는 같은 canned 서버 응답으로 두 SDK를 실행해 요청(경로·메서드·`x-aip-*` 헤더·JSON 본문)과 결과·오류 코드가 같음을 `sdk-parity-wire.test.mjs`가 확인한다(read, aggregate, extension, apply, bundle, create, compose, upsert, operation, stream, jobs와 `signal`·`wait`, files, events, privacy, rag, messages, objects, 쓰기 상태, 응답 유실 복구, 미확정 키, 위임 헤더). `tested`는 양쪽 자체 시험이 있고, `idiom`·`generated`·`ts-only`는 사유를 적은 의도된 차이다. 의도된 차이는 다음뿐이다: TypeScript의 read 캐시(`cache`)와 저수준 `post`·`streamOperation`·`readSse`, Python의 동적 클라이언트가 `/capabilities`를 한 번 가져오는 것(TypeScript는 binding이 가진다), Python의 `report_<resource>`·`window_<resource>`·standalone Decimal `aggregate_decimal` 생성 helper(TypeScript는 `client.report`·`client.window`·`client.aggregateDecimal`).


배포 이름은 `application-intent-protocol-sdk`, import 이름은 `aip_sdk`다(둘은 다르다). 소스에서는 `pip install ./product/python`으로 설치하고, 공개 후에는 `pip install application-intent-protocol-sdk`다([INSTALL](INSTALL.md)). PyPI의 `aip-sdk`는 이 프로젝트와 무관한 제3자 패키지이므로 쓰지 않는다. 최종 배포 이름은 소유자 승인 대상이다. wheel에는 `LICENSE`와 README(long description)가 들어간다. 새 binding과 같은 revision의 SDK를 함께 설치한다. 클린 wheel 빌드·설치와 타입 검사는 `python3 -W error::ResourceWarning -m unittest product.tests.python_sdk_test`, 실제 서비스 검증은 `node --test product/tests/service-smoke.test.mjs`다. 타입 검사는 mypy 2.4.0 또는 uv가 필요하며 도구가 없으면 실패한다. smoke는 TypeScript 소비자가 커밋한 쓰기를 Python 소비자가 같은 key로 재생하는지까지 확인한다.


## UUID Id

`id: Uuid` resource와 그 Ref/X.Id는 safe/decimal 모두 정규 UUID 문자열이다. TypeScript는 리소스별 Id 조건부 타입, Python `gen --lang python`은 NewType(str)와 선택형 Row 타입을 생성한다. read/filter/after/create/apply/수정 입력·pending 복구에 같은 값을 전달한다. 숫자 Id의 V13 규칙은 그대로다. 잘못된 종류의 성공응답은 pending으로 보존한다. [UUID·실 DB 채택 검증](../plan-docs/uuid-adoption/DESIGN.md)을 참고한다.

## Standalone Decimal sums

For a standalone `expose aggregate` whose result is a Decimal, use the generated binding and TypeScript `client.aggregateDecimal({ aggregate: "Ledger.total" })`. It returns an exact decimal string (for example `"9007199254740993.30"`), checked against the declared precision and scale. The existing integer `client.aggregate(...)` API stays `number | null` and rejects a declared Decimal aggregate; it does not convert it to a floating-point number. The Python generated binding exposes `binding.aggregate_decimal(client, "Ledger.total")` for declared standalone Decimal results. Its per-name overload requires the declared input fields, permits only supported direct source-field filters (including `or` over those fields) where `callerFilter read` allows them, and checks the declared result precision and scale. Unknown names are refused before a request; the server remains authoritative for input values, filter bounds and admission. No extra capability request or changed fingerprint is needed. The helper is emitted only when a standalone Decimal aggregate is declared. The existing dynamic `client.aggregate_decimal("Ledger.total")` and `client.read({"aggregate": "Ledger.total"})` remain available; the dynamic helper checks the global Decimal precision limit and `read` returns a one-element list.

Regenerate bindings for definitions exposing standalone Decimal sums: their fingerprint changes to include the result descriptor. Integer-only definitions do not change.

## Optional typed aggregate request sidecar

`aip service gen FILE --aggregate-requests --binding-import MODULE --lang ts|python --out FILE` emits a **separate, explicitly selected local authoring module** (`aip-aggregate-sidecar/1`), not the ordinary binding. First generate the ordinary full binding from the same definition and ID wire, then select its actual module import (for example `./bindings.ts` for TypeScript or `bindings` for Python). The sidecar checks the imported binding's existing fingerprint when loaded. Use a client connected with that binding. The normal generated module bytes, public declarations, SDK wire API, and canonical/legacy fingerprints remain unchanged. `--read-only` is not combined with this option. Python import names must be dotted absolute module identifiers, not file paths. Both local sidecar options require a different output from the normal binding: a direct local self-import or an existing recognizable ordinary generated binding at the selected output is rejected with `OUTPUT_CONFLICT` before writing. Normal binding regeneration and regeneration of a distinct sidecar remain unchanged. This is a local authoring guard, not a resolver for external package imports or custom module maps.

The sidecar exposes `IntegerAggregateRequest` / `DecimalAggregateRequest` and `aggregateInteger` / `aggregateDecimal` (TypeScript), or `aggregate_integer` / `aggregate_decimal` (Python), for the declared result kinds present. It uses generated resource ID types, requires all declared input keys including nullable keys, permits omitted input when no input is declared, and types only the same eligible direct source-field filters and nonnested `or` groups as local aggregate request discovery. An aggregate with no filter member does not accept one, not even `[]`. A Decimal result remains an exact string and an integer result remains `number | null` / `Optional[int]`. Unknown/internal names and wrong result-kind helper calls are type errors.

Use the existing connection and the generated helper, without writing a per-app request type or unsafe cast:

```ts
import type { Id } from "./bindings.ts";
import { aggregateInteger } from "./aggregates.ts";
const stationId: Id<"Station"> = "1";
const completed = await aggregateInteger(client, {aggregate: "Measurement.completedCount", input: {stationId}});
```

```python
from bindings import StationId
from aggregates import aggregate_integer
completed = aggregate_integer(client, {"aggregate": "Measurement.completedCount", "input": {"stationId": StationId("1")}})
```

The helper does not implement a second planner or request validator. Existing runtime SDK and server validation remain authoritative for exact values, ranges, JSON shape, filter cardinality, authorization, adapter capability, and response semantics. The generated Python Decimal helper still validates its declared precision and scale. The explicit regenerated Python integer sidecar also checks the declared non-null count/countDistinct (nonnegative) and non-null signed integer sum result using the existing SDK response primitive and scalar validator. The public return annotation and older dynamic aggregate behavior are unchanged; signed sums may be negative, and empty successful count/sum results are zero. The TypeScript integer sidecar still uses its generic integer result validator; count-specific validation before its read cache remains open. Type annotations alone do not validate dynamic inputs; the local `explain-read` and `catalog --aggregate-requests` flows can examine them before deployment. No runtime or adapter support is inferred from successful sidecar generation.

## Aggregate authorization contract

An aggregate is a separately exposed capability. `sourceAccess` determines which source rows the aggregate may read; the source resource's ordinary `rows read` policy is not uniformly inherited by every measure. The current service contract is intentionally asymmetric:

- `count` applies the source `rows read` like every other measure (fail-closed default), so it counts only rows the caller can read within the `sourceAccess` population and the aggregate's declared `where`. A count that must include hidden rows is a disclosure and has to be declared with `release count public`; treat that number as public and use a restrictive `sourceAccess` and/or `where` when the complete population must not be public.
- `sum`, `min`, and `max` (and the bounded PostgreSQL main candidates `avg`, `countDistinct`, `sumProduct`) apply source `rows read` as a SQL `FILTER`, in addition to `sourceAccess` and `where`. Their values therefore ignore rows hidden by the source resource's row policy. Standalone aggregate calls use this same measure path where their declared measure/result is supported. The bounded additions retain their own limitations: PostgreSQL `avg` requires `groupKey` and nullable Decimal output, and `sumProduct` is restricted to two numeric fields; see [definition syntax](../spec/definition-syntax.md).
- `groupKey` scopes a per-row aggregate. `callerFilter none` rejects a request filter; `callerFilter read` allows only the declared filter capability. A caller filter is not a substitute for the server's `sourceAccess` or `where`, and when the source resource has a `rows read` policy, `callerFilter read` requires the aggregate `where` to imply that policy (see "Public count contract" below).

**A blocked `access` guard answers `null`, not an error (intended, FINAL-16).** An aggregate whose `sourceAccess` is `access name(...) = condition` evaluates `CASE WHEN condition THEN <measure> END`, so its output type is nullable. When the guard is false for the caller: a per-row aggregate (`groupKey`, selected in `expose read`) is `null` in that row; a standalone aggregate (`/read {"aggregate":"Resource.name"}`) answers `WIRE.ACCESS_DENIED` ("집계 접근 권한 없음"). Clients must read `null` as "not disclosed", never as `0`: the same rule as a field hidden by a field policy. An aggregate with `access name = totalOfVisible(R)` has no guard and is never `null` for this reason. Test: `spikes/spike-v2-read` aggregate guard tests and `product/tests/final16-set2-gaps.test.mjs`.

These rules define the noninterference boundary. Hidden source-row changes leave default counts, caller-scoped counts, filtered value aggregates, ordinary reads, and traversed relations unchanged. An explicit `release count public` over a broader population is the one public exception: changes to that population can change the count. Field-hidden values remain unavailable for filtering and sorting, and rejection responses do not disclose the value or matching rows. The denial code/message/retry payload stays the same as hidden values change; `requestId` is intentionally unique correlation metadata for each request.

For example, the service policy regression declares `ownVoteCount` with `sourceAccess callerVotes(actor)` and `where owner = actor`; the source `rows read` is applied to it as well (it only counts the caller's votes). `publicVoteCount` is declared `release count public` and has no `where`, so it counts every source vote permitted by `sourceAccess`. `minOwnVote` and `maxOwnVote` omit `where`; their source Vote `rows read when owner = actor` is applied by the measure. The tests compare both same-organization and cross-organization hidden vote changes, including the full `votes` relation response.

### Public count contract (공개 count 계약)

This section records the contract, its history and the migration. Decided 2026-12-26 (founder-approved fail-closed option, [SEC-01 decision record](../plan-docs/decisions/SEC-01-public-count-visibility-2026-12-26-claude.md)).

**Contract.** `release count` counts the rows selected by `sourceAccess` and the aggregate `where` **that the caller can read under the source `rows read`**, exactly like `sum`, `min` and `max`. Adding hidden rows never changes it, and a caller filter or `input` in `where` cannot probe hidden values. A count that must include rows the caller cannot read is written `release count public` (in the DSL, in the TypeScript/Python embedded form and as `release: "count public"` in the host object forms). Only a public count carries `countScope: "public"` in the facts; the facts and the digest of a default count are unchanged.

| | Rule | Where |
|---|---|---|
| Default count | Applies the source `rows read` as a `FILTER` (`COUNT(CASE WHEN ...)` on MySQL). Hidden-row addition and caller filters cannot change or probe it. A source without `rows read` denies every row, so the count is always 0 and the check reports `DEF.ADVISORY_COUNT_SOURCE_UNREADABLE` | `engine/aip-read/src/plan.rs` `measure`, `sema.rs` `aggregate` |
| `release count public` | Explicit opt-in to the former behavior. A public count without `where` reports `DEF.ADVISORY_PUBLIC_COUNT`; one whose `where` reads the caller's `input` over hidden rows reports `DEF.ADVISORY_PUBLIC_COUNT_INPUT`; a tenant-unscoped one reports `DEF.ADVISORY_TENANT_UNSCOPED_COUNT` | `sema.rs`, `policy_advice.rs` |
| Caller-filter oracle | A **public** count (or another measure) with `callerFilter read` over a source with `rows read` must have a `where` that implies the policy, or `aip service check` fails with `DEF.CALLER_FILTER_POLICY_REQUIRED` (an error, with or without `--dev-checks`). The check is structural: the whole policy, or one branch of a policy written `A or B`, must be an AND term of `where`. A default count is not affected because it filters by `rows read` itself | `sema.rs` `aggregate` |

**Migration from the previous (1.0 draft) behavior.** Before this change `release count` did not apply `rows read` and the value of every where-less count included hidden rows. After it, such a count returns only the readable rows. To keep a deliberately public number (for example a "like" total over rows the viewer does not own) write `release count public`; the old `DEF.ADVISORY_PUBLIC_COUNT` advisory listed exactly these definitions. Definitions whose `where` already implies the source `rows read` return the same value as before. The public-count regression examples retain explicit public scope where their intended population includes otherwise unreadable rows. The SDK types and contract fingerprints do not change.

**History.** The 1.0 draft kept the asymmetric contract (alternatives A and B only: `DEF.ADVISORY_PUBLIC_COUNT` and `DEF.CALLER_FILTER_POLICY_REQUIRED`) because changing response values needed an owner decision. The owner chose the explicit-opt-in design (alternative C combined with the effect of D for the default).

### Standalone and per-row counts

The neutral service policy regression declares `Record.publicVoteCount` in `crates/aip-cli/tests/service_flow.rs` as `release count public`, with no `where` and `callerFilter none`. The verified result is the count of all rows permitted by its declared `sourceAccess`. Ordinary caller-visible counts use the default `release count`; per-row aggregates can additionally be scoped by `groupKey`. These are examples of the current explicit-scope contract above, not a later proposal to change defaults. The same aggregate declaration is used by the service and generated SDK, regardless of the author's application domain.

## 그룹 보고서 (제한된 main 후보, 실제 PostgreSQL 회귀)

서버 `expose read`에 `report category.value, occurred.month; reportSum amount;`를 선언하고 기존 read budget을 둔다. TS 생성 binding의 `client.report("Sale", { order: "sumDesc", limit: 10 })`는 `ReadEnvelope`의 `rows`로 `group0`, `group1`, `count`, `sum`을 받는다. Python 생성 helper `report_sale(client, order="sumDesc", limit=10)`는 동일한 행 목록을 검증한다. 원본 행 정책을 적용하고 그룹 차원/합계 필드는 서버 선언으로 고정된다. Decimal sum은 정확한 문자열(precision 38, 원본 scale), 날짜 버킷은 UTC의 Date다. 직접 value 그룹은 원본 Int/Text의 선언 범위를 유지하며, Text 길이는 Unicode scalar value 수로 센다(바이트나 UTF-16 code unit 수가 아님). 저장 Int의 value 그룹은 Python 생성 helper에서 signed 64-bit 정수를 손실 없이 보존한다(선언한 범위 및 nullable 포함). 계산된 count는 기존 safe integer 결과이며 TypeScript는 정확히 표현할 수 없는 JSON 정수의 보고서 결과를 CLIENT.PROTOCOL_ERROR로 거부한다. 조회와 1:N 관계의 limit는 생략 시 선언한 기본값을 적용하지만 wire의 명시적 null은 유효하지 않다. window select는 배열(빈 배열 포함) 또는 생략을 허용하며 null과 구분한다. Python 생성 report/window의 선택 keyword에 None을 전달하면 기존처럼 해당 옵션을 wire에서 생략한다. 기존 유효한 Time 입력이 UTC 변환으로 연도 경계를 넘은 경우, Time에서 파생된 보고서의 day는 `10000-01-01` 또는 `0001-12-31 BC`, week는 `0001-12-25 BC`, month는 `10000-01-01` 또는 `0001-12-01 BC`의 실제 PostgreSQL 경계 날짜를 결과로 받을 수 있다. 생성 TS/Python은 선언된 해당 Time 버킷에서만 이 경계 결과를 검증하며 일반 Date 입력·일반 행·다른 결과 계약에는 이 형식을 허용하지 않는다. 일반 읽기 및 기존 scalar aggregate와 별도 호출이며 MySQL/임의 timezone 미지원. `reportFilter`가 없는 계약은 호출자 source filter를 계속 거절한다. DATA-04/06의 제한된 다중 차원·그룹 null·minCount 및 정렬/limit PostgreSQL 결과는 [실제 집중 검증](https://github.com/winterholic/Application-Intent-Protocol/actions/runs/48010999078)과 이후 고정 SHA [Verify job](https://github.com/winterholic/Application-Intent-Protocol/actions/runs/48194112862/job/147929477345)에 기록됐다. 이 증거는 전체 최신 SDK/runtime E2E 성공 또는 새 정식 지원 판정을 의미하지 않는다.

서버 `expose read`에 `window <이름> = rank|denseRank|rowNumber|sum <필드>|avg <필드> [partition a, b] order f [asc|desc], … [rows N preceding | rows unbounded preceding]`와 budget `windowRows N`을 선언하면 제한된 window 프로젝션이 열린다(DATA-14, 결정 기록 `plan-docs/decisions/DATA-14-window-projection-2026-12-26-claude.md`). TS 생성 binding의 `client.window("Trade", { window: ["top", "run"], select: ["id", "market"], partition: { market: "A" }, rankAtMost: { top: 3 }, limit: 20 })`와 Python `window_trade(client, window=["top"], select=["id"], rank_at_most={"top": 3})`는 같은 행 목록을 받고 선언한 이름·필드·타입으로 응답을 검증한다. 호출자는 선언된 window 이름만 고르며 partition, order, frame, 식을 보낼 수 없다. window는 행 정책(과 partition 조건)을 통과한 입력 행 전체에 대해 계산한다. 입력이 `windowRows`를 넘으면 일부만 계산하지 않고 `WIRE.WINDOW_INPUT_EXCEEDED`로 거부한다. `partition`은 요청한 모든 window의 partition 키에 대한 동등 조건만 허용하며(값은 필드 타입을 따르고, 참조 partition의 값은 Id wire 형식이다), partition 키는 노출된 비보호 Int·Bool·Text·Date·enum 필드이거나 `expose read`의 `refIds`로 원시 id를 이미 공개한 참조 필드다(`window running = sum qty partition project order qty rows unbounded preceding`, `refIds project`). 공개하지 않은 참조(대상 행이 안 보이면 null)로 묶으면 같은 묶음끼리 숨은 대상을 공유한다는 사실이 드러나므로 `DEF.UNSUPPORTED`다. 이 확장은 기존 정의의 계약 지문을 바꾸지 않는다(참조 partition을 쓰는 새 정의만 새 지문). `rankAtMost`는 순위 window에만 쓴다. sum은 `Decimal<38,원본 scale>`, avg는 `Decimal<38,원본 scale+4>`(0에서 먼 쪽 반올림)로 PostgreSQL과 MySQL 8이 같은 결과를 낸다. 일반 read의 filter·cursor·offset과 섞을 수 없다. 최신 전체 SDK/runtime E2E 성공을 뜻하지 않는다.

자연키 쓰기(DATA-21, 결정 기록 `plan-docs/decisions/DATA-21-composite-upsert-2026-12-26-claude.md`)는 resource에 `unique a, b`와 `expose create`, 전이 `T`와 `expose apply T { target id }`를 두고 `expose upsert { key a, b; onConflict T }`를 선언하면 열린다. TS `client.upsert({ upsert: "Counter", values: {...}, update: {...} }, { key })`와 Python `client.upsert("Counter", values, update, key=...)` 및 생성 helper `upsert_counter(client, values, update)`는 같은 key의 행이 없으면 `values`로 만들고(`outcome: "created"`) 호출자에게 보이는 행이 있으면 `T`를 `update` 입력(`values`/`expect`/`input`)으로 적용한다(`outcome: "updated"`). 충돌 키와 전이는 서버 정의가 정하며 요청에 담으면 `WIRE.UNKNOWN_KEY`다. 삽입은 `expose create`의 allow, 갱신은 `T` 자신의 정책으로 각각 인가하고, 보이지 않는 행이나 다른 unique 제약과 충돌하면 만들기와 같은 `WIRE.ALREADY_EXISTS`이며 아무것도 바뀌지 않는다. 같은 키의 동시 요청은 unique 제약이 중재해 하나만 `created`가 되고 나머지는 같은 행을 갱신한다. 요청은 항상 SERIALIZABLE이라 경합이 심하면 `WIRE.CONFLICT`(retry: later)가 나올 수 있으며 같은 멱등 키로 다시 보내면 안전하다. PostgreSQL은 관리형·비암호화 저장소, MySQL은 채택한 업무 DB에서만 지원하고 MySQL은 create allow가 요청에 없는 필드를 읽으면 거절한다. 미확정 응답은 `retryPending()`으로 같은 키로 복구한다. 최신 전체 SDK/runtime E2E 성공을 뜻하지 않는다.

충돌 전이의 입력 구조는 **첫 생성 전에 검사**한다. 전이에 `input` 또는 `expect`가 선언되면 그 객체와 모든 선언 키를, `patch`가 선언되면 하나 이상의 선언된 필드를 담은 `update.values`를 보낸다. 입력·기대값·패치를 모두 선언하지 않은 전이만 `update`를 생략할 수 있다. 현재 기본 TypeScript와 생성 Python 시그니처(선택적 Python `--write-requests` 포함)는 `update` 생략을 모두 정적으로 허용하고, 비어 있는 patch도 완전히 막지 못한다. 이는 정적 작성 제약의 한계이지 서버가 생략을 허용한다는 뜻이 아니다. 실제 PostgreSQL 양쪽 ID wire에서 첫 생성과 갱신 모두 누락된 payload를 거절하며 기존 키로 올바른 요청을 제출할 수 있음을 검증했다.

조회 캐시(DATA-22, 결정 기록 `plan-docs/decisions/DATA-22-server-query-cache-2026-12-26-claude.md`): 서버는 조회 결과 캐시를 두지 않는다. 채택한 DB의 외부 쓰기, 다른 인스턴스, 정책이 읽는 다른 표의 권한 변경, `now`를 쓰는 정책은 서버가 무효화 시점을 알 수 없어 다른 actor 유출과 stale을 배제할 수 없기 때문이다. 모든 JSON 응답은 `cache-control: private, no-store`이고 `cache` 선언은 정의에서 거절된다. TypeScript의 일반 `client.read`는 클라이언트 인스턴스별 SDK 캐시를 사용한다. `/read` 응답의 `deps`(결과가 의존하는 resource)와 `maxAgeMs`(최대 1초, `now` 정책은 0, 토큰 잔여 수명 이하)를 따르며, 같은 클라이언트의 쓰기 태그와 actor 전환으로 무효화된다. 다른 SDK 인스턴스나 외부 쓰기는 알 수 없다. 직전에 다른 클라이언트가 변경한 결과를 확인할 때는 새 `connect(...)`로 만든 TypeScript 클라이언트에서 읽으면 이전 인스턴스의 로컬 캐시를 사용하지 않는다. 이는 서버가 반환한 읽기 결과를 얻는 방법이며 분산 캐시 무효화나 모든 동시 쓰기에 대한 최신성 보장은 아니다.

### Opt-in typed Python window request sidecar

The standard Python window helper accepts dictionary request options and
continues to validate them at runtime. For statically typed partition keys,
their declared value types (including nullable fields and generated resource ID
aliases), and the names of ranking-only windows, opt into a separate local
module generated from the same definition and ID wire:

```sh
aip service gen app.aip --wire decimal --lang python --out bindings.py
aip service gen app.aip --wire decimal --lang python --window-requests --binding-import bindings --out windows.py
```

For an exposed ordinary Event window with nullable `sector: Sector?` and
`label: Text?` partitions, a ranking window `top` and cumulative window
`running`:

```python
from aip_sdk import connect
from bindings import CONTRACT_FINGERPRINT, SectorId
from windows import window_event

client = connect(base, token, CONTRACT_FINGERPRINT)
rows = window_event(
    client, window=["top", "running"], select=["id", "sector", "label"],
    partition={"sector": SectorId("1"), "label": None}, rank_at_most={"top": 2},
)
```

Use the generated resource ID alias from the matching binding (with the safe
numeric ID wire, the underlying literal is an integer). TypedDict keys are
optional independently of nullable values; omitting a partition key and
selecting its explicit null bucket are different. The sidecar types the union
of all declared partition keys for that resource, matching the existing
TypeScript typed request scope. Runtime validation still rejects a partition
key outside the intersection of selected windows, an unselected ranking
window, invalid scalar formats/ranges, invalid limits and other invalid
requests. No new query feature or permission is introduced; the helper
delegates to the existing generated window function, then checks each returned
ranking value against the declared ranking kind and original request cap. A
rank/rowNumber/denseRank must be at least one and, when `rankAtMost`/`rank_at_most`
was specified for that name, at most that exact captured cap. Equal ranks and
rank gaps from ties are valid, and nonranking sum/avg fields retain their own
existing scalar contracts. TypeScript checks this during its existing typed
read validation before caching. A malformed ranking result is
`CLIENT.PROTOCOL_ERROR`; a subsequent valid response can be read normally.
The generated normal Python window helper retains its frozen existing response
checks; regenerate the explicit Python opt-in sidecar to gain this additional
rank validation.

This Python-only `aip-window-request-sidecar/1` option checks the imported
normal binding fingerprint. It cannot replace the normal binding or be used
with `--aggregate-requests`, `--write-requests`, or `--read-only`;
`--binding-import` is required. TypeScript already exposes typed window
request options and does not need this sidecar. Default generated output and contract fingerprints remain unchanged; valid
server, request, and response semantics are unchanged.

### Opt-in local compose request sidecar (existing server domain)

The existing normal TypeScript compose binding is frozen; some existing
Time/Url constant fields appear as `never`, and source compatibility inferred
from TypeScript primitive types cannot distinguish, for example, Time from
Url or Text from Email. Generate a separate local request helper from the
same definition and ID wire to express the existing declared request precisely:

```sh
aip service gen app.aip --wire decimal --out bindings.ts
aip service gen app.aip --wire decimal --compose-requests --binding-import ./bindings.ts --out compose.ts
aip service gen app.aip --wire decimal --lang python --out bindings.py
aip service gen app.aip --wire decimal --lang python --compose-requests --binding-import bindings --out compose.py
```

For a declared `Draft` compose with `Note` creation from `owner, title,
occurred, link, memo` and parameterless `mark`, use the existing connected
client and explicit local request helper:

```ts
import { composeDeclared } from "./compose.ts";
const result = await composeDeclared(client, {
  compose: "Draft", targets: { ids: [draftId] }, steps: [
    { transition: "mark" },
    { create: "Note", values: { owner: { item: "owner" },
      title: { item: "title" }, occurred: { const: "2026-12-31T03:00:00Z" },
      link: { item: "link" } } },
  ],
}, { key: "draft-note" });
```

```python
from compose import compose_declared
result = compose_declared(client, {
    "compose": "Draft", "targets": {"ids": [draft_id]}, "steps": [
        {"transition": "mark"},
        {"create": "Note", "values": {"owner": {"item": "owner"},
            "title": {"item": "title"}, "occurred": {"const": "2026-12-31T03:00:00Z"},
            "link": {"item": "link"}}},
    ],
}, key="draft-note")
```

A source literal is selected using the exact declared normalized source path
and type: matching raw type (including reference target and Decimal precision/
scale), with nullable source allowed only when the target is nullable. A
normalized direct root identity source (declared `id`) has the literal `""`;
reference constants are not allowed. Nullable create fields remain optional,
and non-reference supported scalar constants use their existing wire values.
Structured/unsupported constants refuse this explicit local generation rather
than widening types. The compiler and server still decide actual admission,
value/range validity, operation limits, transaction and write policy. TS
requires a nonempty step tuple, and Python retains the existing dynamic
nonempty-step check and historical dictionary receipt; no new Python receipt
validation is claimed. Use the generated normal client of the same build.

The explicit module checks the imported binding fingerprint. It cannot replace
the ordinary binding or combine with `--aggregate-requests`, `--write-requests`,
`--window-requests`, or `--read-only`; `--binding-import` is required. This is
`aip-compose-request-sidecar/1`, not a new server capability or public catalog.
Normal/canonical/public binding bytes, fingerprints, and the existing local
ordinary create-only catalog and prior sidecars remain unchanged.

### Opt-in ordinary create request sidecar (existing server domain)

Discover the corresponding typed request structure before authoring a client:
`aip service catalog app.aip --write-requests --wire decimal` emits the local-only
`aip-ordinary-write-requests/1` JSON projection ([schema](../spec/ordinary-write-requests.schema.json)).
Only exposed direct creates affected by the existing sidecar are listed. Each
field uses the existing shared wire-type description with `required` (presence
in the typed request), `nullable` (explicit null allowed), and `databaseDefault`
(declared database-owned omission), independently. A non-null database-default
field is omittable but not nullable; a nullable default field can be omitted or
explicitly null. The catalog and generator share the same eligibility/type
refusal rules. This is not the ordinary/canonical/public catalog and asserts
no adapter capability, actual DB default value, permission, deployment or
successful execution. Use `explain-write` for structural preflight separately;
it does not prove runtime constraints or required-field completeness. The
other catalog projection options cannot be combined with this one.

Generate the normal full binding first. To use existing ordinary direct create
values that the frozen generated binding cannot yet represent (Time/Url and
omission of declared non-null `default database` fields), generate a separate
local module from the same definition and ID wire:

```sh
aip service gen app.aip --wire decimal --out bindings.ts
aip service gen app.aip --wire decimal --write-requests --binding-import ./bindings.ts --out writes.ts
aip service gen app.aip --wire decimal --lang python --out bindings.py
aip service gen app.aip --wire decimal --lang python --write-requests --binding-import bindings --out writes.py
```

Use the existing connected client with the ordinary binding. The sidecar
checks its imported binding fingerprint, and delegates one exposed direct
create to the existing atomic write transport:

```ts
import { connect } from "@aip/sdk";
import { contract } from "./bindings.ts";
import { createOrdinary } from "./writes.ts";
const client = connect(base, token, contract);
const result = await createOrdinary(client, {
  create: "Ticket",
  values: { title: "Example" }, // declared database-default priority omitted
}, { key: "ticket-example" });
```

```python
from aip_sdk import connect
from bindings import CONTRACT_FINGERPRINT
from writes import create_ordinary
client = connect(base, token, CONTRACT_FINGERPRINT)
result = create_ordinary(client, {"create": "Ticket", "values": {"title": "Example"}}, key="ticket-example")
```

The newly generated Python opt-in helper retains the declared created-row
identity expectation until a definitive write result: `Id` must use the
selected exact ID wire, `Uuid` must be the declared UUID string shape, and an
id-less relation's created row must carry `id: None` (including the local
result type). A malformed success remains unsettled under the original key;
`status` validates the receipt without settling it, and `retry_pending()` or
the same-key replay can settle a later valid receipt. Regenerate this helper
and install the matching SDK wheel from the same build. Existing generated
helpers using the dynamic SDK API continue to work with their original
receipt validation; they do not gain this opt-in check without regeneration.
The TypeScript opt-in still uses its existing bundle validator and has not
closed the separate null-on-id-bearing-receipt gap. No default binding output
or dynamic `Client.create` receipt contract is changed.

The same explicit Python `--write-requests` generator also emits
`upsert_<resource>` for each exposed natural-key upsert. For example, with
an existing declared `InventoryBin` using `keeper, code` and the declared
conflict input `delta`, import the opt-in helper instead of the normal one:

```python
from writes import upsert_inventory_bin
receipt = upsert_inventory_bin(client,
    {"keeper": keeper_id, "code": "stock", "quantity": 4},
    {"input": {"delta": 2}}, key="stock-upsert")
```

This reuses the normal generated request/result types; it makes no claim
about new request typing, default omission or upsert capability. The helper
validates the declared `Id` wire or `Uuid` on both `created` and `updated`
receipts before accepting a definitive result. A malformed receipt keeps the
same pending key for status and replay, as with the opt-in create helper.
Regenerate the local sidecar using the matching SDK wheel. The local
create-only request catalog, existing TypeScript sidecar, and unaffected
Python sidecars without an exposed upsert are unchanged. Normal generated
upsert and dynamic `Client.upsert` retain their historical receipt checks.

The create helper is available only for resources with exposed affected direct
create fields. It preserves required vs omitted vs explicit nullable values;
the server still decides validity, authorization and defaults, including all
existing database-owned default behavior. Time/Url use their existing string
wire types. No default/canonical binding bytes or fingerprints, normal SDK
wire shape, public permissions, compose/upsert capability, or database default
authority change. For other unaffected operations, use the normal binding. The local
`aip-ordinary-write-sidecar/1` option is mutually exclusive with
`--aggregate-requests` and `--read-only`; `--binding-import` is required. This
is an explicit compatibility-preserving authoring surface, not a claim that
the frozen canonical SDK-01 mismatch or default-authority decision is resolved.


### Compose에서 선언된 일반 필드 부분 수정 (PostgreSQL)

기존 공개 id 대상 patch-only 전이를 `expose compose { transitions relabel,close; ... }`에 포함하면 같은 부분 값을 선택된 대상 행 전체에 원자적으로 적용할 수 있다.

```json
{"compose":"Piece","targets":{"ids":["1","2"]},"steps":[{"transition":"relabel","values":{"label":"ready"}},{"transition":"close"}]}
``

`values`는 비어 있지 않으며 선언된 일반 scalar patch 필드만 허용한다. 생략된 필드는 보존되고 nullable 필드만 명시적 null로 설정할 수 있다. 전이의 기존 apply 대상 상한과 compose 상한, 같은 범위, 기존 조건 검사 및 원자적 실패/멱등성 규칙을 모두 유지한다. patch 단계는 targets 전용이며 self, input, expect, 상태 전이(to), 효과, delete, 참조/Json/가려진/암호화 필드와 조합할 수 없다. 값 없는 기존 전이는 기존 형태를 그대로 사용한다. 현재 MySQL adapter는 이 신규 patch 단계를 명시적으로 거절한다.


### 명시적으로 허용한 보고서 조건 (PostgreSQL)

일반 읽기에서 이미 공개한 직접 scalar 조건 중 보고서에도 사용할 항목만 선언한다.

```aip
filter status.eq,happened.gte,happened.lt,amount.isNull
report region.value,happened.month
reportSum amount
reportFilter status.eq,happened.gte,happened.lt,amount.isNull
```

TS: `client.report("Metric", {filter:[{field:"status",op:"eq",value:"ready"}], order:"sumDesc"})`. Python: `report_metric(client, filter=[{"field":"status","op":"eq","value":"ready"}], order="sumDesc")`. 조건은 기존 typed filter 검증과 파라미터 바인딩을 사용하여 원본 행 정책과 AND로 그룹화 전에 적용한다. 선언하지 않은 조건, 관계/집계/가려진/암호화 필드, OR/sameChild/트리는 보고서에서 지원하지 않는다. 호출자에게는 로컬 공개 catalog와 인증된 `/capabilities` projection에서 `resources.Metric.read.report.filter`의 선택 조건 목록만 공개되며, 원본 집계/정책 정의는 공개되지 않는다. 필터를 생략하거나 빈 배열을 주면 기존 보고서와 같고, 명시적 null은 거절한다. 차원·합계·Decimal scale·UTC 버킷·정렬·minCount·limit은 기존 서버 선언과 실행 제한을 유지한다. 기존 계약과 MySQL 지원 범위는 넓어지지 않는다.
