# 시작 가이드: 정의 하나로 서버 띄우기

이 문서는 빈 디렉터리에서 시작해 정의 파일 하나를 PostgreSQL에 배포하고, 인증된 호출자가 읽기와 쓰기를 실행하기까지의 순서다. 아래 명령은 같은 순서로 실제 실행해 확인했다(2026-11-21, macOS arm64, PostgreSQL 17, 소스에서 만든 묶음 `1.0.0`. 2026-12-27에 release 묶음으로 1~5단계와 기존 DB 채택 절을 다시 실행했다). 운영 구성, 설정 전체, 마이그레이션은 [제품 서비스 실행](OPERATIONS.md)을 따른다.

무엇이 1.0 지원 범위인지는 [1.0 지원 범위](SUPPORT.md)에, 선언만으로 표현하지 못해 확장으로 풀어야 하는 요구는 [표현력 한계와 확장 우회](LIMITS.md)에 있다. 이 문서는 지원 범위 표의 "정의 검사", "계약 HTTP", "생성 binding", "JWT·principal" 경로를 따라간다. 데이터베이스는 PostgreSQL 17만 지원한다.

AIP는 백엔드를 없애지 않는다. 컨트롤러·DTO·검증·권한·트랜잭션처럼 기능마다 반복되는 코드를 선언 하나와 검증된 실행 엔진으로 옮긴다. 아래 예제 정의(`product/examples/default-starter/app.aip`)에는 서버 코드가 한 줄도 없다. 호출자가 무엇을 읽고 바꿀 수 있는지는 정의가 정하고, 서버가 매 요청마다 최종 검사한다.

기능별로 실행되는 작은 앱(비공개 노트, 재고 원장, upsert 카운터, window, compose, 쓰기 확장)을 바로 돌려 보려면 [쿡북](COOKBOOK.md)을 본다. 각 템플릿은 정의, 매니페스트, 시드, 시나리오 단계를 한 디렉터리에 두고 `node product/tools/templates.mjs run <이름>`으로 격리 PostgreSQL에서 실행한다.

## 요구사항에서 기능 찾기

직접 만들기 전에 아래 표를 먼저 본다. 같은 일을 하는 기능이 이미 있는 경우가 많다. 별도 스케줄러, webhook 서버, 알림 큐를 따로 세우지 않아도 되는 이유다. 전체 기능 목록은 [기능 카탈로그](FEATURE-CATALOG.md)이고 정의 하나가 쓰는 기능은 `aip service catalog app.aip --public`의 `declarations.featuresInUse`에 나온다.

| 하려는 일 | 쓰는 것 | 설명 |
| --- | --- | --- |
| 정해진 시각에 반복 실행(정산, 정리, 만료 처리) | 서비스 설정 `schedules`(cron 5필드, IANA 시간대)가 `operation job`을 연다 | [스케줄과 웹훅 수신](MANAGED-EXECUTION.md#스케줄과-웹훅-수신). 여러 instance와 재시작이 있어도 한 slot은 job 하나로 수렴한다 |
| 시간이 지나면 상태를 바꾼다(기한 지난 예약 취소 등) | 같은 `schedules` + job이 `ctx.data.apply`로 정의의 전이를 부른다 | 만료 조건은 전이의 `from`에, 부를 수 있는 전이는 job의 `access`에 선언한다. 스케줄러 프로세스는 따로 만들지 않는다 |
| 외부 서비스의 webhook 받기(결제, Git 호스트) | 서비스 설정 `webhooks`(서명 검증, 같은 delivery는 같은 job으로 수렴) | [웹훅 수신](MANAGED-EXECUTION.md#스케줄과-웹훅-수신). 받은 본문은 job이 처리하고 응답은 고정 `202`다 |
| 전이가 커밋된 뒤 후속 작업(메일, 재고 반영) | 전이의 `notify` 효과 + 서비스 설정 `outbox_handlers` | 전이와 같은 transaction에 행이 남아 프로세스가 죽어도 후속 job을 잃지 않는다. 같은 절의 "전이 commit 뒤 후속 job" |
| 외부 시스템으로 알림·요청 보내기와 재시도 | job의 `ctx.http.call`(서버 설정 `workers.integrations`), 구독자 URL은 `ctx.webhooks.deliver` | 재시도 횟수와 대기는 [재시도 정책](MANAGED-EXECUTION.md#재시도-정책), 메일·SMS·결제 모듈은 [알림과 결제 모듈](MANAGED-EXECUTION.md#알림과-결제-모듈) |
| 같은 요청이 두 번 와도 한 번만 처리 | 쓰기 호출의 멱등 `key` | 같은 key와 같은 요청은 `replayed:true`로 저장된 결과를 돌려주고, 같은 key에 다른 요청은 `WIRE.IDEMPOTENCY_MISMATCH`다. job과 webhook도 각자 key로 수렴한다 |
| 동시에 고치는 충돌 막기, 중복·범위 위반 막기 | 전이의 `expect version`(낙관적 잠금, 어긋나면 `WIRE.CONFLICT`), `unique`, `Int(0..N)` 범위, `check` | [일반 update](GENERAL-UPDATE.md)와 [표현력 한계](LIMITS.md). 재고 증감은 입력량 전이(`input`)로 한 문장에 처리한다 |
| 파일 올리기와 내려받기 | `objects` 저장소와 `files` capability, 관리 파일 내용 정책 | [파일과 대용량 객체](INFRASTRUCTURE.md#파일과-대용량-객체) |
| 화면을 실시간으로 갱신 | SSE와 WebSocket 연결, 읽기 결과 구독 | [SSE와 WebSocket](INFRASTRUCTURE.md#sse와-websocket) |
| 기존 REST 경로, 여러 인증 방식, webhook에 업무 규격의 동기 응답 | AIP 앞의 게이트웨이(제품 기능이 아님) | 무엇을 게이트웨이에, 무엇을 AIP에 두는지는 [AIP 앞에 게이트웨이를 두는 경우](OPERATIONS.md#aip-앞에-게이트웨이를-두는-경우) |
| 선언만으로 안 되는 계산·외부 호출 | worker 확장(Node, Python) | [관리형 실행](MANAGED-EXECUTION.md), 막혔을 때 우회는 [표현력 한계](LIMITS.md) |
| 기본 한도, 실패 원인, 자주 틀리는 점 | 한 곳에 모은 절 | [기본 한도와 자주 만나는 함정](OPERATIONS.md#기본-한도와-자주-만나는-함정) |

**시험용 시계와 초기화 명령은 없다.** 서버의 "지금"은 DB 시계이고, 시계를 앞당기거나 데이터를 되돌리는 명령(`aip service reset` 같은)은 제품에 없다. 시간 조건은 이렇게 시험한다. 조건이 걸리는 시각 값(기한, 만료일)을 시드 데이터에서 과거나 미래로 직접 정해 넣고, cron을 기다리지 않고 job의 `allow`를 통과하는 주체로 같은 operation을 직접 수락해 한 번 돌려 본다. 결과는 행과 job 상태로 확인한다. 데이터를 비울 때는 개발 DB의 schema를 `DROP SCHEMA ... CASCADE`로 지우고 `init`을 다시 하거나, 시험 전용 schema를 시험마다 새로 만든다.

## 정의를 바꿀 때(개발 흐름)

정의를 고칠 때마다 DB를 지우고 다시 만들 필요가 없다. 변경은 `service migrate`가 계획과 적용 두 단계로 처리하고, 데이터는 그대로 둔다.

```sh
aip service check app.aip                                              # 1. 정의 검사
aip service migrate app.aip --config service.json                      # 2. 읽기 전용 계획: 변경 분류와 digest를 읽는다
aip service migrate app.aip --config service.json --apply <위 digest>  # 3. 검토한 계획 그대로 적용
aip service gen app.aip --wire decimal --out binding.ts --sdk-import @aip/sdk   # 4. binding 갱신, 서버 재시작
```

계획은 변경이 데이터에 닿는지, `backfill`·`convert` 값이 더 필요한지(없으면 계획이 `blocked`), 삭제처럼 되돌릴 수 없는 변경인지를 적용 전에 알려 준다. 기존 행이 새 제약을 어기면 적용이 DDL째 되돌아가고 데이터를 고친 뒤 같은 digest로 다시 적용한다. 적용 뒤 이전 정의로 떠 있던 서버는 `WIRE.DEPLOYMENT_CHANGED`로 거부하므로 새 정의로 다시 시작한다. 지원 범위와 거부 범위는 [변경 배포와 기존 데이터 이관](OPERATIONS.md#변경-배포와-기존-데이터-이관)에 있다. `init`은 새 schema를 만들 때만 쓴다.

## 준비

이미 만든 앱을 서버로 옮길 때는 [앱 매니페스트와 패키징](APP-MANIFEST.md#53-앱별-빌드패키징-wbs-92)을 따른다. 아래는 정의부터 직접 준비하는 개발 흐름이다.

| 필요한 것 | 비고 |
| --- | --- |
| PostgreSQL 17 | 전용 데이터베이스를 쓴다. 다른 버전과 MySQL·MariaDB는 1.0 지원 범위 밖이다 |
| `psql` (PostgreSQL 클라이언트) | 3단계의 데이터 입력과 정리에 쓴다. macOS Homebrew의 `postgresql@17`은 keg-only라 PATH에 없을 수 있다(`brew link` 또는 `/opt/homebrew/opt/postgresql@17/bin`을 PATH에 추가). 서버가 Docker 컨테이너면 `docker exec -i <컨테이너> psql -U <사용자> <DB>`로 대신할 수 있다 |
| Node.js 26 | 개발 토큰 도구와 TypeScript SDK에 필요하다. Python SDK에는 Python 3.9 이상, Python worker 확장에는 서버 호스트의 Python 3.11 이상이 필요하다([설치 안내](INSTALL.md#python-요구)) |
| Rust 1.101.0 | 소스에서 만들 때만 필요하다. 저장소의 `rust-toolchain.toml`이 이 버전을 고정하므로 rustup이면 저절로 받는다. 릴리스 아카이브를 쓰면 필요 없다 |

이 가이드는 **묶음 디렉터리** 하나를 `AIP_HOME`으로 가리키고 거기서 `aip` 실행 파일, 개발 토큰 도구, 예제 정의, SDK를 가져온다. 묶음은 두 방법 중 하나로 얻는다. 저장소 checkout은 두 번째 방법에서만 필요하고 이후 단계는 checkout 없이 빈 디렉터리에서 진행한다.

**방법 1. 릴리스 아카이브.** [설치 안내](INSTALL.md#cli)대로 `aip-<version>-<target>.tar.gz`를 받아 푼다. 풀린 디렉터리가 `AIP_HOME`이다. 안에 `bin/aip`, `tools/dev-jwt.mjs`, `example.aip`가 있다. SDK 파일(`aip-sdk-<version>.tgz`)은 아카이브가 아니라 같은 Release에서 따로 받거나 `npm install @aip/sdk`로 설치한다.

**방법 2. 소스에서 만들기.** 저장소 루트에서 실행한다.

```sh
# PGHOST 같은 PG* 환경 변수가 있는 셸에서도 된다: release 의존 그래프에 테스트 DB 안전장치(aip-test-support)가 없다.
# 테스트 빌드(cargo test)는 여전히 PG* 변수를 거부한다(`PGHOST must be unset`).
cargo build -p aip-cli --release
npm ci --prefix product/sdk-toolchain --ignore-scripts --no-audit --no-fund    # SDK 빌드 도구. 없으면 package.mjs가 SDK_TOOLCHAIN_MISSING으로 멈춘다
node product/tools/package.mjs --out ./artifact --profile release          # 새 디렉터리여야 한다
```

`package.mjs`가 만든 `./artifact`가 `AIP_HOME`이다. `bin/aip`, `tools/dev-jwt.mjs`, `example.aip`, `extensions/`, 그리고 설치용 tarball `sdk/aip-sdk-1.0.0.tgz`가 들어 있다. SDK 소스만 빌드하는 `node product/tools/build-sdk.mjs --out <디렉터리>`는 tarball이 아니라 package 디렉터리를 만든다. tarball이 필요하면 `package.mjs`를 쓰거나 그 디렉터리에서 `npm pack --pack-destination <이미 있는 디렉터리>`를 실행한다.

이제 저장소를 떠나 빈 디렉터리에서 시작한다.

```sh
export AIP_HOME="/path/to/묶음 디렉터리"            # 방법 1은 푼 디렉터리, 방법 2는 <저장소>/artifact
export PATH="$AIP_HOME/bin:$PATH"
export AIP_DATABASE_URL='postgres://user:password@127.0.0.1:5432/aip_demo'   # 비밀번호는 셸에만 둔다. 파일에 쓰지 않는다
mkdir demo && cd demo && cp "$AIP_HOME/example.aip" app.aip
aip --version                                      # aip 1.0.0
```

서비스는 `.env`를 읽지 않는다. 연결 문자열은 설정에 적은 환경 변수 이름으로만 받는다.

## 선택: 복사 없이 빈 정의부터 작성하기 (오프라인)

위의 `app.aip`는 이어지는 서버 실행 예제용이다. 기존 예제를 복사하지 않고 직접 정의하는 법을 익히려면 별도 빈 디렉터리에 `workshop.aip`를 만들고 다음을 입력한다. 이 작은 장비 대여 예제는 공개 문법과 CLI 도움말만 사용한 독립 작성 점검에서 만든 정의다.

```aip
enum CheckoutStatus { OUT, RETURNED }
resource Member {
  fields { id: Id }
}
actor Member

resource Checkout {
  fields {
    id: Id
    borrower: Member
    equipmentLabel: Text(1..100)
    status: CheckoutStatus
  }
  rows read when borrower = actor
  expose read {
    select id, equipmentLabel, status
    filter status.eq
    sort id
    budget { rows 40; depth 1; deadline 1s; cost 100 }
  }
  transition returnEquipment {
    from status = OUT
    to status = RETURNED
    allow borrower = actor
  }
  expose apply returnEquipment {
    target id
    bulk maxRows 1
  }
}
```

- 업무 데이터와 상태를 `resource`, `fields`, `enum`으로 선언하고 호출 주체를 `actor`로 정한다.
- `rows read`와 `expose read`는 각각 읽기 대상과 공개 필드·필터·정렬을 정한다. 루트 읽기의 `budget`에는 rows, depth, deadline, cost 네 값이 모두 필요하다. 위 숫자는 이 예제의 명시적 선택이지 언어의 기본값이 아니다.
- `transition`에서 허용한 상태 변화와 `allow`를 표현하고, `expose apply`에서 호출 계약을 공개한다. 대상이 id 하나여도 `bulk maxRows`를 적는다. 이 예제는 한 번에 한 행만 대상으로 한다.
- 같은 한도나 같은 공개 본문을 여러 번 쓰게 되면 컴파일할 때 펼쳐지는 반복 줄이기 문법을 쓴다. `budget Standard { rows 40; depth 1; deadline 1s; cost 100 }`를 최상위에 한 번 선언하고 각 `expose read`가 `budget Standard`로 부른다. `budget Standard { rows 20 }`처럼 쓴 값은 프리셋을 줄이기만 하며, `rows`·`depth`·`deadline`·`cost`를 프리셋보다 크게 쓰면 `DEF.BUDGET_WIDENS_PRESET`으로 거절된다. `expose apply publish, archive, restore { target id; bulk maxRows 1 }`는 같은 본문의 `expose apply`를 전이마다 쓴 것과 같다(모든 전이를 이름으로 적는다). 두 문법 모두 facts, 실행 digest, 공개 계약, 생성 파일이 직접 펼쳐 쓴 정의와 한 바이트도 다르지 않다. 다섯 작성 형식이 같은 기능을 갖는다(H 형식은 최상위 `budgets`, 읽기의 `"budget": "Standard"` 또는 `{ "use": "Standard", "rows": 20 }`, resource의 `exposeApplyGroups`). 같은 복합 정책식(`and`/`or`)을 세 곳 이상에 그대로 쓰면 `aip service check --dev-checks`가 `DEF.ADVISORY_REPEATED_POLICY`로 `predicate`를 안내한다. 경고일 뿐 정의를 거부하지 않는다.
- 서버가 정해야 하는 값은 필드 타입 뒤 `default`로 선언한다. `author: Member default actor`, `status: Phase default DRAFT`, `createdAt: Time default now`처럼 리터럴, `now`(Time), `actor`(actor를 가리키는 null 불가 참조)를 쓴다. create가 그 필드를 생략하면 서버가 `allow`를 판단하기 전에 채우므로 `allow`가 최종 행을 보고, 권한식에서 상수를 고정하려고 호출자에게 값을 보내게 할 필요가 없다. 이런 필수 필드는 `expose create`의 `fields`에 적지 않아도 되며, 적지 않으면 호출자가 보낼 수 없고(`WIRE.FIELD_NOT_EXPOSED`) 적으면 호출자가 고르거나 생략해 기본값을 쓴다. 호출자가 보낸 명시적 `null`은 생략이 아니다. 전이의 `create` 효과가 생략한 기본값 필드도 같은 값으로 채워지고, `id`·encrypted 필드·`default database`와는 함께 쓸 수 없다. 다섯 작성 형식이 같다(H 형식은 필드 타입 문자열에 `"Phase default DRAFT"`처럼 쓴다). `default`를 쓰지 않은 정의의 facts, digest, 공개 계약, 기본 생성 파일은 바뀌지 않는다.

PostgreSQL에 연결하지 않고 정의와 생성 계약을 확인할 수 있다.

```sh
aip service check workshop.aip --for-postgres-init
aip service catalog workshop.aip --public --wire decimal
aip service gen workshop.aip --wire decimal --lang ts --out workshop.ts
aip service gen workshop.aip --wire decimal --lang python --out workshop.py
```

`check`는 정의와 PostgreSQL 초기화에 필요한 정의 조건을 검사한다. 공개 `catalog`는 선언된 계약(`declared-only`)을 보여 주고, `gen`은 그 계약의 TypeScript/Python binding을 생성한다. 같은 정의·wire의 full binding과 카탈로그 지문은 일치한다. 실제 배포 가능 여부, 인증·인가, 실제 DB 변경 또는 SDK 실행을 이 네 명령만으로 검증한 것은 아니다. 오류의 문법과 진단은 [작성 카드](../spec/definition-syntax.md)와 [정의 진단](../spec/definition-diagnostics.md)을 참고하고, 생성 binding 사용법은 [SDK](SDK.md)를 본다.

이 절은 오프라인 작성 연습이다. 아래 1~5단계의 데이터 입력과 호출은 장비 대여 정의가 아니라 처음 준비한 `app.aip`(Event 예제)를 사용한다.

## 1. 개발용 토큰 만들기

운영에서는 외부 인증 제공자가 RS256 access token을 발급한다. `aip service`는 토큰을 발급하지 않고 개발용 우회도 없다. 로컬에서는 제공자 대역을 하는 스크립트가 키를 만들고 토큰을 찍는다. 서비스가 검사하는 서명·issuer·audience·수명(최대 900초)은 그대로 적용된다. **운영에 쓰지 않는다.**

```sh
TOKEN=$(node "$AIP_HOME/tools/dev-jwt.mjs" --dir ./dev-idp --subject user-42)
```

도구는 묶음 안에 있어 저장소 checkout이 필요 없다. 의존성은 Node.js 내장 모듈뿐이다. 앱 패키지(`package.mjs --manifest`)에는 운영 배포용이라 이 개발용 도구를 넣지 않는다.

`./dev-idp/jwks.json`(공개 키)과 `dev-idp-private.pem`(개인 키, 모드 0600)이 생긴다. 토큰은 15분 뒤 만료되므로 만료되면 같은 명령을 다시 실행한다.

## 2. 설정과 배포

```sh
cat > service.json <<'EOF'
{
  "schema": "aip_demo",
  "database_url_env": "AIP_DATABASE_URL",
  "listen": "127.0.0.1:8080",
  "wire": "decimal",
  "auth": {
    "issuer": "https://issuer.example",
    "audience": "aip-api",
    "jwks": {"kind": "file", "path": "./dev-idp/jwks.json"}
  }
}
EOF
aip service check app.aip
aip service init app.aip --config service.json
```

이 예제 정의는 worker 확장(`Event.confirm`)과 job(`textLengthJob`)도 선언한다. 위 설정에는 `workers`가 없으므로 이 가이드의 읽기와 `Event.mark` 흐름은 그대로 되지만 확장과 job은 쓸 수 없다. 배포 전에 `aip service preflight app.aip --config service.json`을 실행하면 이를 `WORKERS_REQUIRED`(blocking)로 알려 준다. 확장을 켜려면 [관리형 실행](MANAGED-EXECUTION.md)의 `workers` 설정을 더한다.

`schema`는 `aip_`로 시작하는 소문자 ASCII 식별자(63바이트 이하)여야 한다. 다르면 `BAD_SCHEMA`로 거부한다. `check`는 정의를 검사하고, `init`은 새 schema에 테이블과 배포 저널을 만든다. 이미 있는 schema에는 `init`을 쓰지 않는다. 정의를 바꿀 때는 `service migrate`를 쓴다.

### 선택: 로컬 정의와 실행 계획 분석 (후속 고도화, 소스 기준)

다음 명령은 DB에 연결하지 않으며 정의 파일만 읽는다. 2026-12-06 후속 고도화에서 추가한 소스 기능으로, 기존 11월 21일 실행 검증 범위에는 포함되지 않는다. 새 빌드에서 확인할 수 있으며 현재 배포/릴리스의 지원을 뜻하지 않는다.

```sh
aip service catalog app.aip --wire decimal
# 비교할 이전 정의 파일이 있을 때
aip service diff app.aip --against old.aip --wire decimal
printf '%s\n' '{"read":"Event","select":["id","title"],"limit":1}' > read.json
aip service explain-read app.aip --request read.json --wire decimal --actor 1 --now 2026-12-06T00:00:00Z
# 생성된 SQL 텍스트까지 필요한 경우에만 --sql 추가
```

- `catalog`: 선언된 공개 읽기/전이/create/compose/aggregate/extension/operation을 JSON으로 보여 준다. 배포에서 사용할 수 있는지, 호출자 권한이 있는지는 검사하지 않는다. 지문은 기본 full binding 생성과 동일한 wire 기준이다.
  - `applyInputDescriptors`, `extensionDescriptors`, `writeExtensionDescriptors`는 TypeScript binding이 생성하는 동일한 projection을 사용한다. 선언된 apply의 patch/expect/input 및 공개 extension의 입출력·write access 이름을 확인한다. 입력 descriptor가 없는 전이도 `apply` 이름 목록에는 남는다. `createContractDescriptors`, `composeContractDescriptors`, `aggregateContractDescriptors`는 각각 선언된 생성 필드·nullable 생략 가능 여부·ID 타입, compose 대상/값 출처·상수 허용 필드·행 제한, standalone aggregate 출력 타입을 보여 준다. Create/Compose는 생성 TypeScript 타입과 공통 필드 선택 규칙을 사용한다. Aggregate는 선언된 출력 타입을 보여 주며 실제 접근 정책/집계 결과/adapter 지원을 보증하지 않는다. 전체 타입 호환성 판단은 별도다.
  - 단독 집계에 필요한 입력 이름·타입·범위 및 호출자 filter를 찾아 실제 요청을 작성하려면 `aip service catalog app.aip --aggregate-requests --wire decimal`을 사용한다. 전용 로컬 JSON(`aip-aggregate-requests/1`)이며 기본/공개/정본 catalog나 기존 binding 지문을 바꾸지 않는다. [요청 작성 안내](DEVELOPER-WORKFLOW.md#단독-집계-요청-탐색-aip-aggregate-requests1).
- `diff`: 정규화한 실행 facts와 SDK 지문의 차이, resource/operation 및 다른 최상위 section의 이름별 추가·삭제·변경을 보여 준다. 호환성, 정책 안전성, 실제 DB migration 가능성까지 판정하지는 않는다. 실제 배포 계획은 기존 `service migrate` 경로에서 확인한다.
  - `publicSurface`: 공개 read/전이/create/compose/aggregate/extension/operation 및 생성 read descriptor의 이름별 차이. 배열 순서 변경만으로 이름 추가·삭제를 보고하지 않는다.
  - `operationContractDetails`, `readContractDetails`, `readExposureDetails`, `applyInputDetails`, `extensionContractDetails`, `writeExtensionContractDetails`, `createContractDetails`, `composeContractDetails`, `aggregateContractDetails`: 변경된 입력·출력 필드, 읽기 필드·관계 및 노출 설정의 이름/section만 표시한다. 정책식, 입력 값, 구현 원문을 복사하지 않는다. 모든 생성 타입 차이 또는 호환성 판정의 대체가 아니다.
- `explain-read`: PostgreSQL 읽기/집계 planner의 추정 비용, 기한, dependency, 출력 구조를 보여 준다. `--actor`는 가상 내부 actor id이며 토큰이나 인증을 대신하지 않는다. `--now`는 명시적으로 고정한 시각이다. SQL은 선택 출력이고 바인딩 값은 출력하지 않는다. 실제 DB의 EXPLAIN/ANALYZE 또는 권한 검사 결과가 아니다.

- JSON 요청/입력 파일 대신 `printf '%s\n' '{"read":"Event","select":["id"],"limit":1}' | aip service explain-read app.aip --request-stdin --wire decimal --now 2026-12-06T00:00:00Z`처럼 명시적인 stdin을 사용할 수 있다. `explain-write`도 `--request-stdin`, operation/extension은 `--input-stdin`을 쓴다. 기존 파일 옵션과 동시에 쓰지 않으며 같은 UTF-8·1 MiB 상한과 검증을 적용한다.

- `explain-operation`: `aip service explain-operation app.aip --name <선언된 operation 이름> --wire decimal`로 동기/stream/durable operation descriptor와 key 요구 여부를 확인한다. `--input input.json`을 추가하면 동기 operation·stream operation·durable job의 기존 실제 worker 입력 validator를 사용해 로컬에서 입력 record를 검사한다(최대 1 MiB 파일). 입력값이나 validator의 원문 오류 메시지는 출력하지 않는다. `inputValidated`만 해당 검사 결과를 나타내며, worker 실행·출력 검증·인증·인가·배포·요청 envelope(멱등 키 포함) 검사는 하지 않는다. 입력 파일이 없으면 기존 설명 전용 동작을 유지한다.

`explain-read`와 `explain-operation`은 `executionDigest`와 `contractFingerprint`를 함께 제공한다. `explain-read`는 런타임 요청 준비(예: 암호화 필터의 blind index 변환), 실제 adapter 연결, 배포 확인을 하지 않는다. index 후보는 정의 기준 추정이며 인덱스 존재 여부나 실제 성능 측정이 아니다.

이 명령들은 로컬 작성자 도구다. HTTP `/capabilities` 응답이나 기존 binding 지문, 권한 계약을 변경하지 않는다.

## 3. 데이터와 사용자 연결

토큰의 사용자(`sub`)를 앱의 actor 행에 연결해야 요청이 그 사용자로 실행된다. actor 행(여기서는 `member`)은 앱의 데이터이므로 먼저 있어야 한다.

```sh
psql "$AIP_DATABASE_URL" <<'EOF'
INSERT INTO aip_demo.member(id) VALUES (42);
INSERT INTO aip_demo.event(id, member_id, checked, title, link, phase, date)
VALUES (11, 42, false, 'First event', 'https://example.test', 'READY', '2026-01-01T00:00:00Z');
EOF
aip service principal --config service.json bind --subject user-42 --actor 42
```

토큰의 role이나 actor id는 권한으로 쓰이지 않는다. 연결은 서버 DB의 `bind`가 정한다.

**`bind`하지 않은 사용자의 호출은 모두 거절된다.** 서명이 맞는 토큰이어도 연결된 actor가 없으면 `/read`, `/apply`, `/capabilities` 어디서든 `WIRE.UNAUTHENTICATED`("토큰 검증 실패")이고 익명으로 낮춰 주지 않는다. 의도된 동작이다(토큰만으로 호출자를 정하지 않는다). 원인이 `bind` 누락인지 서명·issuer 불일치인지는 응답만으로 구별되지 않으며, 서버 로그의 `cause`(`auth.principal_unbound` 등)나 개발 모드의 `developer_diagnostics`가 알려 준다([인증이 거절될 때](OPERATIONS.md)).

### 시험에서 사용자마다 토큰 만들기

사용자별 권한(행 정책)을 시험하려면 사용자마다 다른 `sub`의 토큰이 필요하고, 각 `sub`를 서로 다른 actor에 `bind`해야 한다. 방법은 둘이다.

**개발 도구로.** 같은 `--dir`에 `--subject`만 바꿔 여러 번 부른다. 키는 한 번만 만들어 재사용하므로 JWKS가 그대로이고 서비스를 다시 띄울 필요가 없다.

```sh
ALICE=$(node "$AIP_HOME/tools/dev-jwt.mjs" --dir ./dev-idp --subject alice)
BOB=$(node "$AIP_HOME/tools/dev-jwt.mjs" --dir ./dev-idp --subject bob)
aip service principal --config service.json bind --subject alice --actor 1
aip service principal --config service.json bind --subject bob --actor 2
```

**시험 코드 안에서.** 프로세스 안에서 키를 만들고 JWKS 파일을 써서 `service.json`의 `auth.jwks.path`로 가리킨다. Node 내장 모듈만 쓰는 예다. issuer·audience는 `service.json`의 `auth`와 글자 그대로 같아야 하고, 수명은 900초 이하다. 운영 토큰은 인증 제공자가 발급하므로 이 코드는 시험 환경 전용이다.

```js
// make-test-tokens.mjs
import { generateKeyPairSync, sign } from "node:crypto";
import { writeFileSync } from "node:fs";

const { privateKey, publicKey } = generateKeyPairSync("rsa", { modulusLength: 2048 });
const jwk = { ...publicKey.export({ format: "jwk" }), kid: "test-idp", use: "sig", alg: "RS256" };
writeFileSync("jwks.json", JSON.stringify({ keys: [jwk] })); // service.json: "jwks": {"kind": "file", "path": "jwks.json"}

const encode = (value) => Buffer.from(JSON.stringify(value)).toString("base64url");
export function tokenFor(subject, seconds = 600) {
  const now = Math.floor(Date.now() / 1000);
  const head = encode({ alg: "RS256", typ: "at+jwt", kid: jwk.kid });
  const body = encode({ iss: "https://issuer.example.com", aud: "aip-api", sub: subject, iat: now, nbf: now, exp: now + seconds });
  return `${head}.${body}.${sign("RSA-SHA256", Buffer.from(`${head}.${body}`), privateKey).toString("base64url")}`;
}
```

`tokenFor("alice")`의 결과를 `Authorization: Bearer ...`로 보낸다. 만료·다른 issuer 같은 거절 경로를 시험하려면 `seconds`나 `iss`를 바꿔 만든다. 이 예는 `product/tests/final16-set2-gaps.test.mjs`가 실제 서비스에 대해 실행한다.

**열 이름 규칙.** 테이블과 열 이름은 정의의 이름에서 정해진다. resource와 필드 이름은 camelCase 대문자 앞에 `_`를 붙여 소문자로 바꾼다(`OrderLine`은 `order_line`, `dueAt`은 `due_at`). **다른 resource를 가리키는 참조 필드(`member: Member`)의 열 이름은 `<필드 이름>_id`다.** 그래서 위 INSERT는 `member`가 아니라 `member_id`다. `member`로 쓰면 다음 오류가 난다.

```
ERROR:  column "member" of relation "event" does not exist
```

열 이름이 헷갈리면 init 뒤에 `psql "$AIP_DATABASE_URL" -c '\d aip_demo.event'`로 실제 구조를 본다. `id`는 `generated by default as identity`라 값을 직접 넣어도 된다.

## 4. 서버 시작과 호출

```sh
aip service gen app.aip --wire decimal --out binding.ts --sdk-import @aip/sdk
FP=$(sed -n 's/^export const contractFingerprint = "\(.*\)";/\1/p' binding.ts)
aip service serve app.aip --config service.json &
```

기동하면 JSON 한 줄이 나온다(`"event":"listening"`). 서버는 loopback HTTP만 연다. 외부에는 TLS reverse proxy를 앞에 둔다. `FP`는 이 정의의 계약 지문이다. 호출자는 자기가 아는 계약을 헤더로 보내고, 서버가 다르면 DB에 닿기 전에 거부한다.

```sh
curl -s localhost:8080/ready                       # 200이면 정의와 DB 구조 검사를 통과한 것
curl -s localhost:8080/read -H "authorization: Bearer $TOKEN" -H "x-aip-contract: $FP" \
  -H 'content-type: application/json' -d '{"query":{"read":"Event","select":["id","title","checked"]}}'
# {"ok":true,"rows":[{"checked":false,"id":"11","title":"First event"}],...}

curl -s localhost:8080/apply -H "authorization: Bearer $TOKEN" -H "x-aip-contract: $FP" \
  -H 'content-type: application/json' -d '{"key":"first-mark","request":{"apply":"Event.mark","target":{"ids":["11"]}}}'
# {"changed":["11"],"ok":true,...}      같은 key로 다시 보내면 "replayed":true, 두 번 실행되지 않는다
```

정의의 `transition mark`는 `member = actor`인 행의 `checked`를 `false`에서 `true`로 바꾸는 것만 허용한다. 호출자는 정의가 `expose`한 필드와 전이 밖의 것을 요청할 수 없다.

토큰 없이 보내면 익명 호출자로 취급한다. 이 예제의 행 정책(`rows read when member = actor`)은 익명에게 행을 주지 않으므로 `"rows":[]`를 받는다. 계약 헤더가 없으면 `WIRE.CONTRACT_REQUIRED`, 지문 형식(소문자 16진수 64자리, 대문자는 거부)이 아니면 `WIRE.BAD_REQUEST`, 형식은 맞지만 서버와 다른 지문이면 `WIRE.CONTRACT_MISMATCH`, 정의가 열지 않은 필드를 고르면 `WIRE.FIELD_NOT_EXPOSED`다. 모든 오류 코드와 재시도 지침은 [`spec/wire-errors.md`](../spec/wire-errors.md)에 있고 `aip explain-code <코드>`로도 볼 수 있다.

### 시각(Time) 값의 형식

`Time` 필드는 입력과 출력의 표기가 다르다. 입력은 `2026-01-01T00:00:00Z`, `2026-01-01T00:00:00+00:00`, `2026-01-01T09:00:00+09:00`처럼 UTC 오프셋이 붙은 시각을 받고(필터 값으로 세 표기를 모두 확인했다) 같은 순간이면 같은 행을 고른다. **출력은 항상 UTC이고 `Z`가 아니라 `+00:00`으로 끝난다.** 위 `date`는 `"2026-01-01T00:00:00+00:00"`로 돌아온다. 응답 문자열을 입력 표기와 문자열 비교하지 말고 시각으로 파싱해 비교한다.

## 5. SDK로 호출하기

HTTP를 직접 쓸 필요는 없다. TypeScript SDK는 생성한 binding으로 타입을 검사하고, 캐시와 미확정 쓰기 복구를 처리한다.

```sh
mkdir app && cd app && npm init -y >/dev/null && npm pkg set type=module >/dev/null
npm install --offline --ignore-scripts "$AIP_HOME/sdk/aip-sdk-1.0.0.tgz"    # 방법 1이면 Release에서 받은 tgz 경로, 또는 npm install @aip/sdk
cp ../binding.ts .
```

```ts
import { connect } from "@aip/sdk";
import { contract } from "./binding.ts";

const client = connect("http://127.0.0.1:8080", process.env.TOKEN!, contract);   // 익명 호출은 토큰 자리에 null
const events = await client.read({ read: "Event", select: ["id", "title", "checked"] as const } as const);
const done = await client.apply({ apply: "Event.mark", target: { ids: ["11"] } } as const, { key: "mark-11" });
console.log(events.rows, done);
```

Node 26은 `.ts` 파일을 그대로 실행한다: `TOKEN=$TOKEN node app.ts`. 첫 실행은 `[ { checked: true, id: '11', title: 'First event' } ]`(Node 객체 출력 형식)와 `{ changed: [ '11' ], ok: true, ... }`를 낸다. 같은 이벤트는 위 curl로 이미 `checked`가 됐을 수 있으며, 그러면 `apply` 결과가 `"changed":[],"unchanged":["11"]`다. 이것도 정상이다. 컴파일하려면 `tsc`로 `binding.ts`와 함께 빌드한다.

Python은 가상환경에 SDK를 설치하고(`pip install application-intent-protocol-sdk`, Release의 wheel, 소스 checkout이면 `pip install ./product/python`. 시스템 Python에 직접 설치하면 PEP 668로 막힐 수 있다, [설치 안내](INSTALL.md#python-sdk)) 생성기로 계약 지문 상수를 만든다.

```sh
aip service gen app.aip --lang python --wire decimal --out binding.py     # binding.py의 CONTRACT_FINGERPRINT가 계약 지문이다
python3 -m venv .venv && .venv/bin/pip install ./application_intent_protocol_sdk-1.0.0-py3-none-any.whl   # Release에서 받은 wheel 경로
```

```python
# call.py
import os
from aip_sdk import connect
import binding

client = connect("http://127.0.0.1:8080", os.environ["TOKEN"], binding.CONTRACT_FINGERPRINT)
print(client.read({"read": "Event", "select": ["id", "title", "checked"]}))      # rows 목록
print(client.apply({"apply": "Event.mark", "target": {"ids": ["11"]}}, key="mark-py-11"))
```

`binding.py`가 있는 디렉터리(위 `app/`이 아니라 `demo/`)에서 `TOKEN=$TOKEN .venv/bin/python call.py`로 실행한다. 익명 호출은 토큰 자리에 `None`을 준다. 두 SDK는 같은 멱등 key 공간을 쓴다. 전체 API는 [설치 SDK](SDK.md)를 따른다.

## 기존 PostgreSQL 채택하기 (introspect)

이미 운영하는 앱의 테이블을 옮기지 않고 그대로 저장소로 쓰는 경로다. AIP가 업무 테이블에 DDL을 실행하지 않고(`businessDDL: []`) 별도 schema에 매핑 view와 배포 저널만 만든다. 위 1~4단계와 달리 `init` 대신 `introspect`와 `adopt-external`을 쓴다. 예제 데이터는 [`product/examples/adopt-legacy-shop/legacy.sql`](examples/adopt-legacy-shop/legacy.sql), 검토를 마친 정의는 같은 디렉터리의 `app.aip`다. 아래 순서는 `product/tests/adopt-existing-db.test.mjs`가 실제 PostgreSQL에서 그대로 실행한다.

```sh
# service.json은 2단계와 같고 "schema"만 AIP가 새로 만들 이름(예: aip_shop)이다. 기존 테이블의 schema(여기서는 shop_legacy)와 달라야 한다
aip service introspect --config service.json --source-schema shop_legacy --out draft.aip --mapping-out mapping.json
aip service check draft.aip
```

`draft.aip`는 테이블마다 resource를 만들지만 **모든 읽기를 거부**한다(`rows read when false`). actor 이름도 자리표시자인 `actor principal`이다. 누가 무엇을 읽고 바꿀 수 있는지는 정의를 쓰는 사람이 정한다. 초안을 고쳐 `actor`를 실제 사용자 resource(`actor Customers`)로 바꾸고, 행 정책(`rows read when customer = actor`), `expose read`, 필요한 전이를 더한다. 기존 DB가 값을 채우는 열(`status ... default database`)은 초안이 표시해 둔 대로 둔다. 완성형은 [`product/examples/adopt-legacy-shop/app.aip`](examples/adopt-legacy-shop/app.aip)다.

```sh
# service.json에 "external_mapping": "./mapping.json"을 더한다
aip service check app.aip
aip service adopt-external app.aip --config service.json                       # 계획만 출력한다. businessDDL이 비어 있는지 확인하고 digest를 읽는다
aip service adopt-external app.aip --config service.json --apply <위 digest>   # 확인한 계획 그대로만 적용한다. 다시 실행하면 alreadyApplied
aip service provision --config service.json                                    # rate limit·outbox 같은 인프라 테이블
aip service principal --config service.json bind --subject user-1 --actor 1    # 토큰의 사용자와 customers.id = 1을 연결한다
```

기존 PostgreSQL의 `numeric(p,s)`는 동일한 `Decimal(p,s)`로 introspect·채택한다(정확히 같은 precision/scale, 기존 허용 범위 `1 ≤ p ≤ 38`, `0 ≤ s ≤ p`, nullable 일치). 무제한 `numeric`, 음수 scale, precision을 넘는 scale 및 다른 typmod의 자동 변환은 거절한다. 유효한 기존 DB default의 생략·명시 null 처리는 기존 계약 그대로이고, 이 매핑은 원본 데이터의 정제·변경이나 암호화 타입 지원 확대가 아니다. [실제 검증](../plan-docs/1.0-product-standard/evidence/DATA-01-PG-Decimal-adoption-and-numeric-workflow-2026-12-31.md).

기존 PostgreSQL의 opaque `Json` 읽기 필드는 실제 `jsonb` 컬럼만 정확히 매핑한다(nullable 일치, 물리·선언 DB default 없음). SQL `json`, 문자열/배열을 자동 변환하지 않는다. Json 필드 대입 또는 Json을 포함한 resource의 생성(생성 목록 생략·compose·internal 포함)은 거절하고, Json 값을 바꾸지 않는 다른 명시적 필드의 일반 수정은 기존 계약을 따른다. 기존 데이터는 옮기거나 재작성하지 않는다. typed List/Record 저장이나 Json 쓰기·암호화·MySQL 지원을 추가하는 것은 아니다. [실제 검증](../plan-docs/1.0-product-standard/evidence/DATA-01-PG-read-only-Json-adoption-2026-12-31.md).

이후 `gen`, `serve`, 호출은 4~5단계와 같다. `Orders.cancel`을 호출하면 `shop_legacy.orders`의 행이 직접 바뀐다. 다른 고객의 주문은 정책 때문에 읽히지도 바뀌지도 않는다. `serve`는 `adopt-external` 뒤 기존 테이블의 열 기본값이나 구조가 달라지면 기동을 거부한다. 운영에서는 `serve`가 쓰는 DB 역할과 `adopt-external`을 실행하는 migration 역할을 나눈다([DB 역할](DATABASE-ROLES.md)). 정의를 바꿔 다시 배포하는 절차는 [변경 배포](OPERATIONS.md#변경-배포와-기존-데이터-이관)를 따른다.

## 정리하고 다음으로

```sh
kill %1 && psql "$AIP_DATABASE_URL" -c 'DROP SCHEMA aip_demo CASCADE'
```

- 1.0이 지원하는 범위와 조건: [1.0 지원 범위](SUPPORT.md). 호환 약속과 업그레이드 때 달라지는 진단: [호환 표](../COMPATIBILITY.md).
- 부모·자식 동시 생성(`bundle`의 `refs`)과 입력량 증감(`input`)은 선언만으로 된다(PostgreSQL). 계산 집계, nullable 정렬과 cursor, 확장 입력의 배열처럼 선언만으로 안 되는 요구와 확장 우회: [표현력 한계와 확장 우회](LIMITS.md).
- 정의 문법: [`spec/definition-syntax.md`](../spec/definition-syntax.md). 진단 코드는 `aip explain-code DEF.<코드>`.
- 정의를 바꿔 배포: [변경 배포와 기존 데이터 이관](OPERATIONS.md#변경-배포와-기존-데이터-이관).
- 서버 확장(Node·Python), durable job, 파일, 이벤트: [관리형 실행](MANAGED-EXECUTION.md)과 [서버 인프라](INFRASTRUCTURE.md). 확장 코드가 의존해도 되는 인터페이스와 호환 약속은 [확장 ABI](EXTENSION-ABI.md).
- 운영 인증과 TLS: [IdP 운영](IDP-RUNBOOK.md), [제품 서비스 실행](OPERATIONS.md#tls-reverse-proxy-검증).
- 새 릴리스로 올리기와 되돌리기: [릴리스 업그레이드와 롤백](OPERATIONS.md#릴리스-업그레이드와-롤백).

### 실행 전 검증·설명 수용 근거 (2026-12-24)

[RC31 개별 Core 시험](https://github.com/winterholic/Application-Intent-Protocol/actions/runs/51270011602/job/158372294271) (실행 SHA `d55d1bb93ab454ea32329a04e129662ad705ca86`): 다섯 작성 형식에서 devChecks on/off가 실행 facts와 계약을 바꾸지 않음, 필수 타입/정책 및 row/depth/cost 제한 거절 유지, 설명의 executed/authorizationChecked/costMeasured=false, 입력·바인딩 값 비노출, CLI 잘못된 입력 거절을 확인했다. read/aggregate 추정은 실제 DB 실행·실측이 아니며 write/compose의 상한은 실제 영향 행 수가 아니다. durable job 설명은 선언 및 입력 검증이며 해당 단위 시험은 synthetic durable facts를 사용했다. 전체 Core와 출시 gate에는 별도 실패가 있었으므로 이 항목의 성공을 전체 검증 통과로 해석하지 않는다.
