# 반복 검증과 보완 목록

이 목록은 현재 코드의 검증 범위와 다음 조사 순서를 관리한다. 테스트 수가 전체 안전성이나 운영 준비를 보증하지는 않는다. 변경마다 재현 또는 음성 대조를 먼저 확인하고, 좁은 회귀 테스트와 관련 통합 검증 뒤 커밋한다.

## 새 checkout 준비

Rust/Cargo와 rustfmt·clippy, Node.js 26, npm, Python 3, PostgreSQL client/server가 필요하다. Rust는 `rust-toolchain.toml`이 고정한 1.101.0(`scripts/rust-toolchain.sh`가 CI와 게이트에서 같은 값을 따른다)과 PostgreSQL 17을 쓴다. Python 3은 호스트 문자열의 실제 의미와 정적 추출 결과를 대조하는 core 검사에도 사용한다. 아래 명령은 저장소 루트에서 실행한다.

Python binding 및 private Worker 타입 검증은 하나의 고정 도구 resolver(`scripts/python_typecheck_tools.py`)를 공유한다. mypy는 명시한 `AIP_MYPY`(2.4.0 실행 파일), PATH의 정확한 mypy 2.4.0, 기존 `uv run --no-project --with mypy==2.4.0 mypy` 순서로 선택한다. 명시한 도구가 없거나 버전이 다르면 다른 실행 파일로 조용히 대체하지 않고 실패한다. pyright 1.1.414는 기존 로컬 미설치 조건에서만 선택 사항이며, 설치된 잘못된 버전 또는 명시한 잘못된 경로는 실패다. CI와 release의 `AIP_REQUIRE_PYRIGHT=1`은 그대로 필수다. Resolver 자체는 설치하지 않고 실제 uv 실행에 기존 고정 버전 정책만 전달한다.

검증용 Python과 JSON schema/분석 도구용 Python은 분리할 수 있다. `AIP_TOOLING_PYTHON=/absolute/prepared/python`을 선택하면 FAST tooling-tests, full Verify의 public declarations schema·tools/script discovery가 해당 실행 파일을 그대로 사용한다(생략 시 `python3`). 선택한 환경에서 `jsonschema`를 import할 수 있어야 한다. 사전 검사에 실제 패키지 버전이 기록되며, CI/release의 기존 고정 버전은 4.26.0이다(FAST도 동일 pin을 별도 임시 venv에 설치). 선택한 실행 파일이나 의존성이 없다면 다른 Python을 자동 탐색·설치하거나 schema 검사를 건너뛰지 않는다. 일반 SDK/Worker typecheck용 Python 및 DB 검증은 별도 기존 경로를 유지한다.
생성 파일의 `--warn-return-any`와 실제 소비자의 정상/잘못된 입력·반환 타입을 검사하며,
검사기가 없으면 건너뛰어 성공으로 세지 않는다. Python SDK suite는 ResourceWarning을 오류로 실행한다.

```sh
npm ci --prefix spikes/spike-0-ts --ignore-scripts --no-audit --no-fund
npm ci --prefix product/sdk-toolchain --ignore-scripts --no-audit --no-fund
Before running DB-backed tests, set `AIP_TEST_DATABASE_URL` to a worker-owned `aip_test_*` database and `AIP_TEST_ADMIN_URL` to its maintenance database on the same explicit high port. Leave every `PG*` variable unset. The shared guard rejects missing DSNs, implicit libpq settings, and the PostgreSQL default port before any connection.
`psql -X "$AIP_TEST_DATABASE_URL" -Atc 'SELECT 1'`
bash tools/verify.sh
```

테스트는 현재 OS 사용자로 로컬 PostgreSQL에 접속한다. DB와 schema 생성 권한이 필요하다. 기존 PoC E2E는 고정 이름의 `aip_*` 테스트 DB를 초기화하므로 전용 개발·CI PostgreSQL에서 실행한다. 제품 경로 테스트는 임시 owned schema를 사용한다. 같은 PostgreSQL에서 검증 명령을 동시에 여러 번 실행하지 않는다.

`tools/verify.sh`는 누락된 도구·compiler·DB 연결 또는 검사 실패 시 즉시 실패한다. 의존성이 준비된 로컬 환경에서는 `CARGO_NET_OFFLINE=true bash tools/verify.sh`로 Cargo의 network 사용을 막을 수 있다.

## DB 없는 빠른 개발 preflight (후속 고도화)

`bash tools/verify.sh --portable`은 Node/Python만 준비된 전체 checkout에서 실행할 수 있는 좁은 회귀 모드다. JSON 경계·WebSocket·cache/lifetime·앱 evidence·worker fixture·backlog 구조 검사를 실행하며, 기존 full gate와 동일한 10개 Node 테스트 파일 목록 및 Python job fixture 명령을 공유한다. 두 언어는 독립적으로 실행하고 실패 시 첫 nonzero 상태를 반환한다. Rust/DB/설치 SDK·전체 transport 계약 검증이나 clean SHA 증명은 하지 않는다. Node 26 권장(격리 테스트는 Node 22의 type stripping으로도 실행 확인). 다음 contract preflight는 더 넓은 SDK 계약 및 컴파일 검증용이며, release gate를 대체하지 않는다.



`tools/verify-contract-preflight.sh`는 기존 full gate에 앞서 독립적인 compile 및 SDK 실패를 한 번에 수집하기 위한 로컬 명령이다. Node.js 26 및 Python 환경, compile 모드에는 Rust toolchain과 잠긴 Cargo 의존성이 필요하다. DB DSN을 읽거나 DB를 기동하지 않는다.

```sh
bash tools/verify-contract-preflight.sh sdk       # mock/injected transport SDK 회귀만
bash tools/verify-contract-preflight.sh compile   # root/engine fmt, workspace·PoC·MySQL·broker·crypto compile
bash tools/verify-contract-preflight.sh           # 두 묶음 모두
```

시작·종료 SHA와 dirty 상태를 확인한다. 계약 preflight와 앱 표현력 runner는 명시적으로 `git status --porcelain=v1 --untracked-files=all --ignore-submodules=none`을 사용해 로컬 Git의 미추적 파일·submodule 표시 설정에 의해 변경을 숨기는 일을 방지한다. 명시적인 빈 preflight mode는 잘못된 인자로 거부한다. 시작/종료에 dirty tree가 있거나 SHA가 달라지면 각 단계 결과를 남기되 fixed-SHA 근거로 사용할 수 없음을 알리고 nonzero로 종료한다. 중간 변경 후 복원을 검출하는 격리 실행은 아니므로 출시 증거는 여전히 새 checkout이 필요하다. 각 독립 단계는 실패해도 다음 단계를 실행하며 통과/실패 단계 수를 요약하고, 하나라도 실패하면 명령 전체가 nonzero다. compile은 root 및 제품에 연결된 7개 독립 엔진의 fmt, workspace·선택 feature·독립 엔진의 all-target compile 및 prototype CLI 테스트 target compile을 확인한다. sdk는 TS의 16개 transport/JSON/RAG 회귀 파일과 Python의 5개 injected-transport 테스트 클래스를 실행한다. 오케스트레이션 자체 회귀는 `python3 -m unittest discover -s tools -p 'test_contract_preflight.py'`로 검증하며 가짜 명령의 통과를 실제 SDK나 Rust 성공으로 세지 않는다. 테스트 target의 typecheck는 포함하지만 링크 및 실행을 보증하지 않는다. 생성 SDK·설치 smoke, 독립 엔진 전체 suite 실행, 실제 DB/worker/broker/socket 검증은 포함하지 않는다. 기존 `tools/verify.sh` 및 release-candidate 17개 workflow를 대체하지 않으며 자동 CI를 추가하지 않는다.

앱 패키징의 의존성 preflight는 manifest에서 고정한 SHA-256과 실제 읽은 package.json/lockfile/requirements bytes를 비교한다. 입력이 바뀌거나 앱 외부를 가리키면 빌드 전에 거부하며, 실제 복사에서도 같은 검사를 반복한다. 기존 로컬 의존성 금지 범위에 bare 상대 경로 및 npm lock link를 포함한다. Python requirements는 주석도 올바른 UTF-8이어야 한다. 이 검사는 의존성 설치·공급망 서명·취약점 검사 또는 모든 파일시스템 race에 대한 격리 보장이 아니다.

## 개발 중 CI 실행 정책 (2026-12-12)

- 일반 main push/PR은 원격 CI를 자동 실행하지 않는다. 변경 단위의 좁은 회귀·관련 통합 검사와 독립적으로 완결된 커밋/푸시는 유지한다.
- 개별 원격 검증은 Actions에서 필요한 workflow를 수동 실행한다. 큰 작업 묶음 완료 시 `gh workflow run release-candidate.yml --ref main`으로 20개 필수 workflow를 같은 SHA에서 실행한다. 이 workflow는 게시하지 않는다.
- 실행 중 충돌하지 않는 다음 작업을 진행할 수 있다. 마지막 전체 통과 SHA와 현재 main SHA를 구분하고, 결과/실행 URL/미검증 범위를 진행 기록에 남긴다. 취소·누락·실패·다른 SHA의 성공은 통과로 간주하지 않는다.
- 주간 의존성 취약점 확인과 탐색적 동시성 일정은 커밋과 독립된 기존 예외로 유지한다. 릴리스 브랜치/태그의 candidate 게이트와 태그 기반 배포 조건, release environment 승인 및 RELEASE_BLOCKED 판정은 완화하지 않는다.
- `Release` 수동 실행은 패키징 dry-run이다. 출시 또는 게시 승인을 뜻하지 않는다.

## 검사 범위

| 검사 | 확인하는 것 | 별도 확인이 필요한 것 |
|---|---|---|
| `cargo fmt --all --check` | root workspace 포맷 | workspace 밖 spike·prototype 포맷 |
| workspace `clippy --lib --bins -D warnings` | 제품 및 PoC 실행 코드 | DB 실실행 |
| 제품 3 crate 및 CLI `poc-runtime`·`mysql` `clippy --all-targets` | 인증·migration·service·CLI와 feature별 테스트 | lint 성공은 테스트 실행 성공을 뜻하지 않음 |
| `cargo test --workspace --locked` | compiler, PoC E2E, JWT, migration/adoption, 제품 CLI | workspace에서 제외된 엔진의 독립 테스트 |
| 제품 엔진 v1~v6의 독립 Cargo suite·all-targets clippy | 다섯 작성 형식, 스칼라·SQL·읽기·전이·정원 경쟁·worker·transport·SDK | 외부 broker/provider 실실행 |
| prototype CLI suite | 공유 생성기와 SDK 타입 export·실제 소비자 컴파일·committed lock | legacy prototype 운영 배포 |
| 선택한 SDK/transport Node 단위 테스트 | cache TTL·무효화, 세션 교체, pending 복구, 계약/Id 응답 검사 | 실제 HTTP transport E2E, 브라우저 |
| 설치 SDK 테스트 | offline pack/install, declaration closure, strict 타입 음성 대조, 출력 보호 | 실제 IdP·배포 환경 |
| 마지막 CLI build | 테스트 feature 조합 뒤 제품 실행 파일 복원 | 실행 파일 재배치와 worker 실행 |

`.github/workflows/verify.yml`은 수동 실행 또는 release-candidate 호출에서 core 검증과 Linux worker 격리 경계 검사를 Ubuntu 및 폐기 가능한 PostgreSQL 17 fixture에서 실행한다. durable worker의 Node/Python job·retry·cron·서명 webhook·notify outbox와 설치 SDK smoke는 별도 [Linux worker jobs workflow](../.github/workflows/worker-jobs-linux.yml)에서 Bubblewrap을 적용해 실행한다. 이 결과가 macOS Seatbelt 동작을 대신하지는 않는다. GitHub Actions 구성의 근거는 [PostgreSQL service container 공식 문서](https://docs.github.com/en/actions/tutorials/use-containerized-services/create-postgresql-service-containers)다.

[Database contracts](../.github/workflows/database-contracts.yml)는 별도의 SCRAM PostgreSQL 17에서 잘못된 runtime 비밀번호의 `DB_CONNECT` 거부와 문서화된 최소 권한을 확인한다. MySQL 8.4·MariaDB 11.4의 전용 service container에서는 ignored live fence·DDL drift·capability gate를 명시적으로 실행한다. 누락된 URL을 skip으로 통과시키지 않는다. MariaDB의 제품 read/write profile 거부와 job-store profile 지원을 구분한다. CI 서비스는 runner가 소유·정리하며 로컬 DB나 기존 컨테이너는 사용하지 않는다.

## 제품 실행 및 엔진 회귀

```sh
node --test product/tests/service-smoke.test.mjs
cargo test --manifest-path spikes/spike-v6-transport/Cargo.toml --locked
```

첫 명령은 재배치한 binary와 설치한 SDK로 decimal/safe 두 wire를 검사하고 Node/Python worker도 실행한다. Linux에서는 기본 Bubblewrap, macOS에서는 `sandbox-exec`가 적용된다. Ttakkari sandbox가 macOS `sandbox-exec`를 막는 경우 일반 macOS Terminal에서 [worker smoke 스크립트](../scripts/verify-macos-worker-smoke.sh)를 실행한다. Core 검증 뒤 실행할 때는 마지막 build의 제품 binary를 사용한다.

제품 패키징은 일곱 역사적 호환 wrapper가 모두 없는 독립 정식 checkout을 허용하지만, 전체 Verify 및 호환성 검증은 해당 wrapper 전부와 정식 source owner를 요구한다. 일부 wrapper만 있는 checkout은 패키징에서도 거부되고, 전부 없는 checkout은 Verify의 ownership 검사에서 실패한다. `SOURCE_SHA256SUMS`의 호환 경로 포함 여부가 두 입력 종류를 구분한다. 제품 패키징 성공은 이 검증을 대신하지 않는다.

v1~v6과 `spike-v11-dev-checks`의 전체 독립 suite와 prototype CLI는 `tools/verify.sh`에서도 실행한다(clippy와 test 두 루프). root target 디렉터리를 공유해 이미 빌드한 의존성을 재사용한다. `spike-v11-dev-checks`는 `crates/aip-service`가 `load` 경로에서 호출하는 제품 엔진이라 목록에 넣었다(감사 P1-1).

`spikes/spike-v7-migrate`는 의도적으로 목록 밖에 둔다. 근거: 어떤 제품 crate도 이 crate를 의존하지 않는다(`grep spike-v7 -r --include=Cargo.toml`은 root workspace의 `exclude` 한 줄과 자기 매니페스트만 찾는다). 제품 migration은 `crates/aip-migrate`의 별개 구현이다. v7은 RK-10 마이그레이션 실험으로 남기며, lockfile 점검은 `tools/dependency-check.sh`(Dependencies workflow)가 계속 맡는다. 시험을 돌리려면 `cargo test --manifest-path spikes/spike-v7-migrate/Cargo.toml --locked`를 직접 실행한다(전용 PostgreSQL 필요). v7을 제품 경로에 연결하면 그때 목록에 넣는다.

## 2026-10-06 보완

- CLI가 FIFO를 열며 멈추는 반례를 재현했다. Unix에서 nonblocking open 후 실제 descriptor의 일반 파일 여부를 검사한다. 정의·설정·migration·DB CA 입력에 회귀 검사를 연결했다. 정상 파일, 크기 상한과 생성 출력 원본 보호도 같은 테스트 모음에서 확인한다.
- Compiler가 없는 checkout에서 SDK builder가 일반 `BUILD_FAILED`만 반환하던 반례를 재현했다. 이제 설치 명령과 구체 오류를 반환하고 출력 부모 디렉터리도 만들지 않는다. 기존 node_modules가 없는 임시 checkout에서 lockfile 설치와 SDK build를 별도로 실행했다.
- 기존 root workspace의 포맷 차이를 정리하고 반복 검증 명령과 CI를 추가했다. 실제 결과는 [VERIFICATION](VERIFICATION.md)에 별도 회차로 남긴다.
- V7 migration의 lockfile이 현재 읽기 엔진의 TLS 의존성과 맞지 않아 `--locked`가 검증 시작 전에 실패했다. 기존 패키지 버전을 유지하고 빠진 의존성을 동기화한 뒤 같은 `--locked` 명령으로 재검증했다.

## 다음 조사 순서

| 순서 | 영역 | 현재 근거와 다음 검증 |
|---|---|---|
| 1 | 깨끗한 Linux checkout | [첫 CI](https://github.com/winterholic/Application-Intent-Protocol/actions/runs/37482679158)는 core Rust 230·Node 53개 통과. worker 격리와 durable job smoke는 [2026-10-14 Linux run](https://github.com/winterholic/Application-Intent-Protocol/actions/runs/38511151991)에서 확인. workspace 밖 나머지 엔진의 전체 Linux 회귀는 별도 |
| 2 | HTTPS JWKS rotation·장애·동시성 | 파일 rotation과 HTTPS loader는 기존 테스트가 있으나 remote cache 갱신 전체 흐름은 별도 검증 필요. 새 kid, 같은 kid 교체, unknown-kid 연속 요청, timeout 뒤 복구를 검사 |
| 3 | 실제 TLS reverse proxy | 현재 loopback와 HTTPS fixture까지만 검증. proxy 뒤 origin·header·body limit·종료 중 요청을 확인 |
| 4 | migration 장애 복구 | rollback·동시 적용·재시도 테스트는 있음. 실제 backend/process 종료 및 커밋 응답 유실 시 journal/catalog/data 비교를 추가 |
| 5 | 부하와 자원 회수 | 요청/DB/worker 기한 테스트는 있음. 혼합 부하·느린 클라이언트·취소 누적에서 연결·프로세스·메모리 회수를 측정 |
| 6 | SDK 및 브라우저 | 현재 설치·단위·로컬 smoke와 과거 prototype Chrome 기록을 구분. 제품 서비스의 실제 브라우저 CORS·세션 갱신·pending 복구를 재실행 |
| 7 | 전체 테스트 lint | root `clippy --all-targets -D warnings`는 CLI 통합 테스트의 기존 `unwrap_used`로 실패. 메시지가 유용한 실패 진단으로 보완하고 전체 검사를 연결 |
| 8 | 배포 메타데이터 | LICENSE와 모든 Cargo·package·pyproject 표기를 MIT로 맞췄다(2026-10-13, D-A27). 공개 배포 시 SPDX 표기만 재확인 |

외부 IdP 계정·운영 proxy·다른 OS worker 격리·대형 테이블 운영 변경은 이 로컬 검증으로 확인하지 않았다. 최종 문법·Id wire·쓰기 조합의 Open 결정을 테스트 결과만으로 확정하지 않는다.

## 2026-10-10 operation 회귀

현재 지원과 실제 예시는 [EXECUTION](EXECUTION.md)을 따른다. `tools/verify.sh`에 client `operations.test.ts`를 연결했다. V1의 다섯 작성 형식·실제 principal resource 호환·범위 metadata, migration의 관리형 신원·actorMode 전환 차단, CLI의 실제 JWT·worker 실행 중 revoke·배포 wire 불일치·정책 migration이 core 검사에 포함된다. CLI operation worker 회귀는 macOS에서만 실행하므로 Linux core가 이 worker 경계를 증명하지 않는다.

V6의 별도 `operations` 테스트는 Node/Python × safe/decimal에서 계약·입출력·Unicode 범위·정수 안전성·false allow·ctx 호출·deadline·다른 사용자·catalog를 검사한다. 설치 SDK smoke도 같은 네 조합에서 typed operation을 호출하고 범위 밖 입력을 거부한다. strict 소비자에는 잘못된 operation 이름/입력의 타입 음성 대조를 포함한다. worker·transport 전체 suite와 설치 smoke는 위와 같이 core 뒤 순서대로 실행한다.

위 문장은 2026-10-10 동기 operation 회차의 검사 범위다. 그 뒤 durable job·file·event·HTTP broker 경로가 추가됐다. Linux worker job 실행은 별도 [2026-10-14 검증 회차](VERIFICATION.md#linux-격리-workerjob-smoke-2026-10-14)와 [Linux worker jobs workflow](../.github/workflows/worker-jobs-linux.yml)를 본다. 현재 경로와 나머지 검증 범위는 아래 회차 및 [관리형 durable execution](MANAGED-EXECUTION.md)을 따른다.

## 관리형 durable execution 회차

이 회차는 durable enqueue/status/cancel/result, lease reclaim과 worker restart, owner 및 operation scope 재검사, managed file quota/expiry, event replay cursor와 pruning, named outbound HTTP configuration 및 outcome journal 경계를 추가 검증 대상으로 삼는다. 구체적인 테스트 경로는 `spikes/spike-v6-transport/tests/durable.rs`, `crates/aip-execution/tests/{jobs,files,events,integrations}.rs`, `crates/aip-service/src/lib.rs` unit tests, `spikes/spike-v6-transport/client/jobs.test.ts`, 그리고 `product/tests/service-smoke.test.mjs`다.

2026-10-11에는 core, 전체 v4 worker 및 v6 transport suite를 실행해 exit 0을 확인했다. 별도 artifact의 설치 SDK smoke도 Node/Python × decimal/safe 네 조합에서 Job 성공·멱등 재생과 기존 read/write 경로를 검사했다. 실제 명령·결과와 환경은 [VERIFICATION의 해당 회차](VERIFICATION.md#관리형-durable-execution-2026-10-11)에 기록했다. v12 타입 회귀 테스트의 개발자 절대 경로도 제거해 이동한 저장소에서 재실행했다.

이 검사는 외부 provider의 실제 운영 계정·exactly-once 효과·SSE/WebSocket·대용량 object storage·Linux filesystem 격리를 증명하지 않는다. effect가 PENDING/UNKNOWN인 상태에서 자동으로 외부 mutation을 다시 보내지 않으며, 외부 요청과 PostgreSQL commit 사이의 crash ambiguity는 `WIRE.EFFECT_UNKNOWN`으로 남길 수 있다. 자세한 범위·보존 상한·설정 방법은 [관리형 execution 문서](MANAGED-EXECUTION.md)를 따른다.


## 2026-10-12 인프라 보완

현재 설정은 [INFRASTRUCTURE](INFRASTRUCTURE.md), broker는 [BROKERS](BROKERS.md), RAG는 [RAG](RAG.md)를 따른다. 이전 회차의 “pool·분산 제한·cgroup·직접 브라우저 인증·외부 broker·RAG 미구현”은 당시 상태다. 이번 회차는 bounded pool과 취소 시 폐기, PostgreSQL 분산 fixed-window 제한, 선택 cgroup v2, 첫 프레임 WebSocket 인증, Kafka/RabbitMQ route, GCS HMAC 및 공식 SDK 서버 어댑터, 기본 PostgreSQL RAG를 추가한다.

재검증 명령:

```sh
bash tools/verify.sh
cargo test --manifest-path spikes/spike-v6-transport/Cargo.toml --locked --target-dir target
cargo clippy -p aip-service -p aip-execution --features external-brokers --all-targets --locked -- -D warnings
cargo test -p aip-execution --features external-brokers --test brokers --locked
node --test product/tests/google-storage-provider.test.mjs
python3 -m unittest product.tests.google_storage_provider_test
```

v6 production_faults는 혼합 요청의 quota·연결 회수, 부분 upload disconnect, 느린 WebSocket 소비자와 권한 폐기를 검사한다. db_commit_lifetime은 실제 PG COMMIT 성공 응답만 유실시켜 결과 불명확성과 SDK pending 복구를 검사하며, 연결 순서 대신 실제 쓰기 여부로 장애를 주입한다. rag_transport는 실제 HTTP·PG·rate limit을 활성화한 서비스의 권한 재검사와 재기동 preflight를 검사한다.

Linux cgroup 강제 제한은 cgroup workflow, Kafka/RabbitMQ 실제 전달은 brokers workflow, TLS MinIO는 object-storage workflow에서 별도 실행한다. live fixture 검사는 기본 ignored 상태이며, 명시 실행 시 환경 변수가 없으면 실패한다. 기본 test 성공을 실제 cloud/broker 연결 성공으로 기록하지 않는다. 실제 AWS/GCP IAM·CORS·ADC·운영 계정, broker SASL/TLS cluster failover, 운영 장시간 부하와 SLO는 별도 검증 대상이다.

독립 Sol high 검토 뒤 broker 전송 실패의 업무 delivery 예산 소모, 빈 inbound 순차 대기, 일시 장애의 서버 전파, 큰 poison 입력과 ID 충돌 반복, RAG 동기 점수화, admission 전체 기한을 보완했다. `messages`는 delivery budget=1로 전송 실패를 5회 반복하고 stale release를 거부하는 회귀를 추가했다. `rag_engine`은 단일 runtime에서 다른 요청 진행과 동점 순서를, admission은 실제 PG lock 대기 중 절대기한을 검사한다. 실제 broker 장애·DLQ는 위 외부 workflow에서 별도로 실행한다.
