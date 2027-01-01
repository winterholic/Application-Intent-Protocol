# 앱 패키지 설치와 변경배포

`package.mjs --manifest`로 생성한 패키지에는 독립 실행 도구 `tools/app-deploy.mjs`가 들어 있다. 대상 서버에는 패키지와 Node.js가 필요하다. Rust·npm 빌드 도구·원본 checkout은 필요하지 않다. 현재 지원하는 네이티브 target은 macOS arm64/x64와 Linux GNU arm64/x64이며, 실제 빌드 target과 서버 OS/CPU가 일치해야 한다.

## 설치

```sh
# 신뢰한 경로에서 받은 패키지를 새 디렉터리에 설치한다.
node /incoming/bundle/tools/app-deploy.mjs install --out /srv/my-app/1.0.0
node /srv/my-app/1.0.0/tools/app-deploy.mjs check
```

체크섬 전체와 실제 파일 목록을 대조하고 symlink·특수 파일·경로 탈출·기존 출력 덮어쓰기를 거부한다. BUILD의 바이너리 해시, APP_CONTRACT의 입력 파일 해시와 계약 digest, APP_SHA256SUMS 및 필수 SDK·binding·배포 도구 layout도 대조한다. 앱 이름과 SemVer는 작성 시의 형식과 일치해야 하며, `BUILD.json`의 선택 feature 목록은 앱 선언의 중복 제거·정렬 결과와 같아야 한다. 앱이 대상을 제한했으면 실제 빌드 대상도 그 목록에 있어야 한다. 이 검사는 메타데이터의 일관성을 검사하는 것이며 바이너리의 실제 컴파일 옵션이나 provenance를 독립 증명하지 않는다. 선언된 정적 자산의 파일 또는 디렉터리도 실제 존재해야 한다. 빈 마운트 디렉터리는 파일 체크섬에 나타나지 않아도 설치 검증에서 누락을 거부한다. 복사 후에도 원본 digest와 대조한다. 실패하면 이번 명령이 만든 설치 디렉터리만 회수한다. 체크섬은 무결성 확인용이며 서명이나 배포자 신원 인증을 대신하지 않는다. 실행 전에 신뢰한 배포 채널에서 패키지를 받아야 한다.

설치 디렉터리는 불변으로 유지한다. 운영 설정·JWKS·로그·의존성 환경·업로드 파일은 밖에 둔다. 패키지 안에 임의 파일이나 `node_modules`를 추가하면 무결성 검사에서 거부된다. Node 의존성 사전 검사는 package.json과 lockfile의 직접·개발·선택·peer 의존성 명세를 대조하고 잘못된 JSON/UTF-8 및 객체 형식을 거부한다. 설치 검증도 선언된 npm package.json/lockfile 및 Python requirements/lockfile이 체크섬과 앱 계약의 실제 입력 목록에 있는지 확인한다. 동일한 파일이 확장 입력으로도 사용될 수 있다. 이는 전체 전이 의존성 설치 성공을 보장하지 않는다. 고정 명세에 필요한 의존성은 운영자가 별도 환경에 설치하고 worker의 `runtime_executable`, `read_only_paths`, 허용 환경으로 제공해야 한다. 이 도구는 패키지 관리자의 설치 스크립트를 자동 실행하지 않는다. 명시적인 상대 `workers.runtime_executable` 경로와 PATH 조회는 엔진을 실행하는 패키지 루트 작업 디렉터리를 기준으로 사전 확인한다(외부 운영 설정의 `workers.directory` 경로와 구분한다). 재배치 후에도 동일한 외부 런타임을 참조하려면 절대 경로를 권장한다. 사전 확인은 `--version`과 격리 도구의 존재만 확인하며 실제 worker 기동·격리 구현 검증은 엔진 단계에서 별도로 수행한다. 환경 준비는 사용하는 확장의 import 방식과 OS sandbox 경계까지 검증해야 한다.

## 설정과 사전 검사

`check`는 패키지 자체의 정의를 검사하며 외부 설정을 사용하지 않는다. `check --config`처럼 사용되지 않는 인자, 잘못된 동작, 누락된 외부 설정 경로 및 유효하지 않은 migration 승인 digest는 패키지 파일을 읽기 전에 명확한 인자 오류로 거부한다.

외부 설정 JSON은 기존 [service 설정](../crates/aip-service/README.md)을 따른다. 예를 들어 `/srv/my-app/operator/service.json`:

```json
{
  "schema": "aip_my_app",
  "database_url_env": "APP_RUNTIME_DATABASE_URL",
  "migrate_database_url_env": "APP_MIGRATION_DATABASE_URL",
  "listen": "127.0.0.1:8080",
  "wire": "decimal",
  "allowed_origins": ["https://app.example.com"],
  "auth": {
    "issuer": "https://issuer.example",
    "audience": "aip-api",
    "jwks": { "kind": "file", "path": "jwks.json" }
  }
}
```

DSN은 위 두 환경 변수로 주입한다. 내장 DB 주소나 기본 schema를 선택하지 않는다. migration 역할과 runtime 역할의 실제 권한·접속 문자열은 운영자가 기존 최소 권한 절차로 준비한다. `init/plan/migrate`는 migration 환경 변수(없으면 명시한 runtime 변수), `serve/preflight`는 runtime 변수를 검사한다. 설정에 개인키·credential URL·직접 password/secret/token 값을 넣으면 거부하고 값은 출력하지 않는다.

패키징 시 실제 복사된 엔진과 정의로 `service check`를 수행한다. WRITE 확장이 선언된 경우 manifest의 `enable_writes: true`가 필요하며, 잘못된 worker 진단 응답은 무시하지 않는다.

worker가 있는 앱은 `workers.directory`를 **설치한 패키지의 `app/<extensions.directory>`**로 지정한다. 상대 경로는 운영 설정 파일 기준이다. 언어와 `enable_writes`가 manifest와 일치해야 한다. Linux는 `auto` 또는 `linux_bubblewrap`, macOS는 `auto` 또는 `mac_sandbox`만 허용한다. 사전 검사는 worker 설정의 boolean·경로·실행 파일 타입을 확인하며 문자열 truthiness로 쓰기 권한을 추론하지 않는다. runtime 실행과 격리 도구 존재를 확인한다. 실제 sandbox 실행·의존성 import·DB/JWKS·schema fence는 제품 `serve`가 최종 검증한다. `preflight` 성공만으로 기동 성공을 주장하지 않는다.

```sh
node /srv/my-app/1.0.0/tools/app-deploy.mjs preflight --config /srv/my-app/operator/service.json
```

패키지의 `config.example.json`은 manifest에 `extensions`가 있으면 `workers` 블록(`directory: "./app/<확장 디렉터리>"`, `language`, `enable_writes`, `isolation: "auto"`)을 이미 싣는다. `directory`는 설정 파일 기준이므로 설정을 패키지 밖으로 옮기면 설치 경로의 절대 경로로 바꾼다. 앱 manifest가 `config_template`을 직접 정하면 그 파일을 그대로 쓴다. 패키지의 `bindings.ts`는 실제 해시가 확인된 템플릿의 `wire`와 같은 ID wire로 생성되며, 템플릿이 없거나 `wire`가 생략됐으면 엔진 기본값인 `decimal`을 사용한다. 명시할 값은 `decimal` 또는 `safe`뿐이다. 외부 운영 설정의 다른 값은 `preflight`, `init`, `plan`, `migrate`, `serve`에서 명령 실행 전에 거부하며, 생략과 두 유효한 값은 허용한다. 운영자가 패키지 밖의 설정에서 wire를 달리 정하면, 배포와 같은 wire로 client binding을 별도 작업 디렉터리에 다시 생성해야 한다. 외부 운영 설정의 선택적 `database_adapter`는 생략 또는 null을 허용하며, 명시한 값은 기존 엔진과 같이 주변 공백과 영문 대소문자를 무시한 `postgres`, `mysql`, `mariadb`만 허용한다. 이 검사는 값 형식만 확인하며 DB 연결 방식, 환경 변수에서 선택한 adapter, feature 또는 실제 지원 범위를 확장하지 않는다.

### 실패 원인 분류

`init/plan/migrate`가 실패하면 엔진의 원문 오류는 비밀 보호를 위해 전달하지 않고, 엔진이 stderr에 낸 실패 `code`만 아래 분류로 바꿔 `cause`(와 `engineCode`)로 알려 준다. 분류에 없는 코드는 `UNCLASSIFIED`다.

| `cause` | `engineCode` | 뜻과 조치 |
| --- | --- | --- |
| `DB_UNREACHABLE` | `DB_CONNECT`, `DB_CONFIG`, `DB_CA_CONFIG` | DB에 연결하지 못함. 주소, 포트, 자격 증명, TLS 확인 |
| `SCHEMA_EXISTS` | `SCHEMA_EXISTS` | `init`이 이미 있는 schema를 만나 거부함. 다른 schema 이름을 쓰거나 `migrate` 사용 |
| `DB_PRIVILEGE` | `DB_PRIVILEGE` | migration 역할의 CREATE 권한 부족 |
| `PLAN_DIGEST_MISMATCH` | `PLAN_CHANGED` | 승인한 digest가 현재 DB 또는 정의와 다름. `plan`을 다시 실행해 새 digest 검토 |
| `SCHEMA_NOT_INITIALIZED` | `SCHEMA_NOT_READY` | migration metadata가 없는 schema. `init`을 먼저 실행하거나 schema 이름 확인 |
| `DEPLOYMENT_DIGEST_MISMATCH` | `WIRE.SCHEMA_MISMATCH` | 배포된 schema와 정의가 다름 |
| `CONFIG_INVALID`, `MIGRATION_INVALID` | `BAD_CONFIG`, `BAD_MIGRATION` | 설정 또는 migration 선언 오류 |
| `ENGINE_NOT_RUNNABLE`, `ENGINE_TIMEOUT`, `ENGINE_SIGNALED` | (없음) | 엔진을 시작하지 못했거나 시간 초과, 신호 종료 |

`init`의 `DB_INIT`(분류 전 단일 코드)는 `SCHEMA_EXISTS`, `DB_PRIVILEGE`와 그 밖의 SQL 실패로 나뉘었다. 분류는 PostgreSQL SQLSTATE만 보며 서버 메시지는 읽지 않는다.

## 초기화·기동·종료

```sh
# 빈 schema 최초 1회만. 이미 있는 schema는 기존 엔진이 거부한다.
node /srv/my-app/1.0.0/tools/app-deploy.mjs init --config /srv/my-app/operator/service.json

# foreground. systemd 등의 서비스 관리자가 이 명령을 소유한다.
node /srv/my-app/1.0.0/tools/app-deploy.mjs serve --config /srv/my-app/operator/service.json

# 별도 프로세스에서 확인. HTTP 200만 성공이며 redirect는 따라가지 않는다.
node /srv/my-app/1.0.0/tools/app-deploy.mjs health --config /srv/my-app/operator/service.json
node /srv/my-app/1.0.0/tools/app-deploy.mjs ready --config /srv/my-app/operator/service.json
```

종료는 서비스 관리자가 supervisor에 SIGTERM을 보낸다. supervisor는 엔진에 전달하고 종료를 기다린다. 재기동은 종료 완료 후 같은 `serve`를 다시 실행한다. PID 파일로 다른 프로세스를 찾아 죽이거나 자동 백그라운드 daemon을 만들지 않는다. 사용자의 macOS backend를 재시작하는 명령은 아니다. 실제 운영 HTTPS·Origin·프로세스 관리자·재시작 정책은 서버 운영 설정에 속한다.

## 변경배포

```sh
node /incoming/new-bundle/tools/app-deploy.mjs install --out /srv/my-app/1.1.0
node /srv/my-app/1.1.0/tools/app-deploy.mjs plan --config /srv/my-app/operator/service.json

# 출력 JSON의 output 안에 제품 엔진의 원래 계획·digest가 있다.
# 계획과 백업을 검토하고 기존 서비스를 종료한 다음 정확한 digest만 적용한다.
node /srv/my-app/1.1.0/tools/app-deploy.mjs migrate --config /srv/my-app/operator/service.json --digest <reviewed-64-hex-digest>
node /srv/my-app/1.1.0/tools/app-deploy.mjs serve --config /srv/my-app/operator/service.json
node /srv/my-app/1.1.0/tools/app-deploy.mjs ready --config /srv/my-app/operator/service.json
```

`--migration /absolute/path/to/migration.json`은 `plan`과 `migrate`에 동일하게 지정할 수 있다. digest를 자동 승인하거나 파괴 DDL·principal·migration journal·schema fence를 우회하지 않는다. worker 경로를 쓰는 설정은 새 패키지의 경로로 갱신해야 한다. migration 실패 시 새 버전을 기동하지 않고 제품 DB 상태와 계획을 확인한다. 오류 출력은 비밀 보호를 위해 상세 subprocess 원문을 생략한다. 같은 설정으로 제품 명령을 직접 실행하면 엔진 진단을 볼 수 있다.

이전 디렉터리로 실행 파일을 바꾸는 것은 DB 롤백이 아니다. schema fence가 구버전을 거부할 수 있다. 운영자는 변경 전 애플리케이션 및 관련 인프라 schema의 일관된 백업과 복원 절차를 준비해야 한다. 복원 이후 쓰기는 소실될 수 있고 외부 효과는 DB 복원으로 취소되지 않는다. 무중단 전환·원격 서버 배포·자동 백업복원·OS 보안 설정 변경은 이 명령이 수행하지 않는다.

## 검증

```sh
node --test product/tests/app-deploy.test.mjs
node --test product/tests/app-package-e2e.test.mjs
# Docker가 필요하며 자신의 PostgreSQL 컨테이너만 만들고 회수한다.
node --test product/tests/app-deploy-live.test.mjs
```

live 검사는 원본 입력과 중간 번들을 지운 뒤 설치 디렉터리에서 init, 인증 HTTP read/apply, SIGTERM 종료·재기동, 잘못된 digest 거부, 새 nullable 필드 migration, 데이터·멱등 기록 보존, 구버전 정의의 fence 거부, 변경 전 PostgreSQL dump 복원 후 이전 패키지의 조회·멱등 기록을 확인한다. 이는 일회용 PostgreSQL에서의 제품 통합 검증이며 운영 서버 배포 증거가 아니다.

Linux에서 `AIP_TEST_APP_DOCKER=1 AIP_TEST_APP_WORKERS=1`을 설정하면 [Docker 이미지 실행](DOCKER.md)과 Node/Python의 설치 SDK·실제 HTTP·격리 worker·durable job을 두 Id wire로 추가 검증한다. worker 검사는 패키지의 정의·확장·binary·SDK를 사용하며 원본 앱 입력은 지워져 있다. 검증 harness와 TypeScript compiler·Python SDK 시험 helper는 checkout에 남아 있으므로 서버뿐 아니라 검사 도구도 checkout 없이 동작한다는 주장은 아니다. macOS에서는 두 Linux 전용 단계가 명시적으로 `NOT RUN`이다.


## Opt-in prepared Node worker dependency staging

For a Node worker with a tracked npm lock and an explicitly prepared local runtime dependency tree, the first-party [stage/verify workflow](NODE-WORKER-STAGE.md) installs a fresh immutable bundle plus exact sibling `node_modules`, verifies an observed-byte receipt, and supplies a narrow reviewed worker mount. It does not execute npm/scripts or prove Auto worker isolation; ordinary install/serve behavior is unchanged.
