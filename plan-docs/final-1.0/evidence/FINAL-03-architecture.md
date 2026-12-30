# FINAL-03 제품 핵심 구조와 책임 정리

작성: Track H, 기준 SHA는 `origin/main` 6c2cb8af 위에서 시작해 7d97e547까지 푸시했다. DB 근거는 PostgreSQL 17과 MySQL 8.4다. 추측은 `확인 필요`로 표시한다.

## 1. 의존 그래프

`aip` 바이너리(`crates/aip-cli`)는 항상 아래를 링크한다(`cargo tree -p aip-cli -e normal --depth 1`).

| 묶음 | crate | 비고 |
| --- | --- | --- |
| 제품 서비스 | `aip-service` | `aip service ...`의 전부 |
| PoC(`.aipoc`) 컴파일러 | `aip-syntax`, `aip-sema`, `aip-ir`, `aip-pg`, `aip-plan` | 기능 flag 없이 항상 링크. `parse/check/ddl/ir/core/explain/diff/gen-ts/check-docs` |
| 경계 상수 | `aip-contract` | PoC 명령(`contract`)과 제품이 함께 쓴다(아래 4절) |
| PoC 런타임 | `aip-runtime`, `tracing-subscriber` | **`poc-runtime` feature에서만.** 없으면 `run/migrate/rekey/token/diff --against`가 `poc_runtime_disabled()` |

`aip-service`의 직접 의존(`cargo tree -p aip-service -e normal --depth 1`)은 다음과 같다.

- 제품 crate: `aip-auth`, `aip-crypto`, `aip-execution`, `aip-migrate`, `aip-contract`.
- spike crate 7개: `spike-v1-fixture`, `v2-read`, `v3-write`, `v4-worker`, `v5-sdk`, `v6-transport`, `v11-dev-checks`.
- 제품 그래프에 없는 spike: `spike-v7-migrate`, `spike-0-ts`.

`spikes/*`는 워크스페이스 `exclude`지만 **제품 핵심 의존**이다. 이름과 달리 PoC 전용이 아니며, 이번 작업에서 삭제하거나 제외하지 않았다.

실제 호출(`aip-service`가 spike에서 가져가는 것, 요약):

| spike | 제품이 쓰는 것 |
| --- | --- |
| v1-fixture | `digest`(marker digest의 단일 정의), 정의 로드·facts 생성 |
| v2-read | 읽기 계획, id wire(`IdWire`) |
| v3-write | 쓰기 transition 계획 |
| v4-worker | worker 능력(`capability`), 확장 실행 |
| v5-sdk | 계약 fingerprint(`contract_fingerprint_with_*`), 호환 manifest, 공개 카탈로그, SDK 생성, `Scope` |
| v6-transport | HTTP 서버(`listen_*`), 인증 연동, rate limit, tenancy, durable job |
| v11-dev-checks | `--dev-checks` 조언 |

## 2. 제품 경로와 순수 PoC 경로

| 항목 | 1.0 `aip service` 바이너리(`poc-runtime` 없이) | 비고 |
| --- | --- | --- |
| `aip-service`, `aip-auth`, `aip-crypto`, `aip-execution`, `aip-migrate` | 포함 | 제품 |
| spike v1 ~ v6, v11 | 포함 | 제품 핵심. 이름만 spike |
| `aip-contract` | 포함 | `PROTOCOL_VERSION`만 제품이 가져간다(4절) |
| `aip-syntax/sema/ir/pg/plan` | 포함(PoC 명령 때문) | 제품 service는 정의 파싱에 spike-v1 경로를 쓰고 이 crate들을 호출하지 않는다 `확인 필요`(호출 grep 기준) |
| `aip-runtime` | 제외 | `poc-runtime` 전용 |
| spike-v7-migrate, spike-0-ts | 제외 | 제품 그래프에 없음 |

같은 이름이지만 뜻이 다른 것:

| 이름 | PoC(`.aipoc`) | 제품 |
| --- | --- | --- |
| `aip check` / `aip service check` | `aip_sema`로 `.aipoc` 검사 | `.aip`·`.e.ts`·`.e.py`·`.h.ts`·`.h.py` 검사 |
| `aip migrate` / `aip service migrate` | `poc-runtime` 빌드만 동작 | 관리형 migration(`plan/apply`, marker, facts digest) |
| `aip explain`, `contract`, `diff` | `.aipoc` | `service explain-*`, `catalog`, `diff` |
| tenant | `.aipoc`의 `via tenant`/`cross tenant` 언어 특성(`aip-sema` to_core, `aip-syntax` ast) | `service.json`의 `tenancy` 섹션(RLS 울타리, `aip service tenancy enable`, `x-aip-tenant`). SUPPORT.md 13번은 이 제품 기능만 뜻한다 |

## 3. 책임 지도

| 결정 | 어디서 | 비고 |
| --- | --- | --- |
| 설정 읽기 | `lib.rs::configuration_with_mode` | 이제 읽기 / `parse_configuration` / `anchor_paths` / `validate_configuration` / gate 다섯 단계 |
| 설정 규칙 검증 | `lib.rs::validate_configuration`(Config만 읽는 순수 함수), `validate_integrations_shape`, `validate_models_shape` | 단위 시험 가능 |
| adapter 선택 | `adapter.rs`(`Adapter`, `resolve`, `effective`, `Surface`, `refusal_on`) | 이전엔 문자열 비교 11곳 |
| 빌드/기능 gate | `lib.rs::require_built_features_mode`, `adapter::Adapter::refusal_on` | 명령 표는 `commands()`가 같은 규칙에서 유도 |
| 기능 지원/선언/설정 매핑 | `preflight.rs::SECTIONS`(Track E 표) | 지원 행 번호는 SUPPORT.md와 시험으로 묶임 |
| 정의 정책 | 정의 → spike-v1/v2/v3 계획 → facts | 서버가 요청마다 facts로 판정 |
| 서비스 조립(PG) | `lib.rs::serve` | 인증, worker, broker, infrastructure를 모아 `listen_with_infrastructure` 호출 |
| 서비스 조립(MySQL) | `mysql_service.rs::serve` | 같은 설정 → `listen_relational_with_worker_writes` |
| transport | `spikes/spike-v6-transport/src/server.rs`(Track B 소유, 이번에 수정 없음) | |
| DB adapter | PG: `aip-migrate`, `tokio-postgres`. MySQL: `mysql_service/_jobs/_tenancy/_adopt/_auth/_effects` | |
| 배포 facts 읽기 | `deployed.rs::read`(PG 운영 명령 8곳) | 아래 5절 |

## 4. 중복 판정 목록과 처리

처리 완료(커밋 SHA는 7절):

1. **adapter 판정**: 문자열 비교 11곳, MySQL 계열 판정 3곳, MariaDB 거부 문구 4곳(하나는 문구가 달랐다), `EXTERNAL_MAPPING_REQUIRED` 조회 4~5곳, adapter별 명령 표 리터럴. 이제 `adapter.rs` 한 곳이다. 명령 표는 시작 gate에서 유도하고 두 표가 어긋나면 실패하는 시험이 있다(이전 주석은 "시험이 둘을 묶는다"고 했으나 그 시험이 없었다). 동작 변화는 하나다: adapter 매트릭스의 MariaDB 문구가 공유 문장으로 바뀌었다.
2. **계약 surface 판정(실제 어긋남)**: MySQL 시작 경로는 호환 manifest를 설정에 따라 좁은 surface(`apply`, `extensions`)에 묶었는데, listener는 `ed0237a1` 이후 항상 all-extensions fingerprint를 알린다. worker가 없는 MySQL 배포는 기본 scope로 만든 manifest를 `COMPAT_CONFIG InvalidScope`로 거부했다. 한 상수 `SERVED_SCOPE`로 통일했다(회귀 시험이 수정 전 `InvalidScope`로 실패, MySQL 8.4에서 수정 후 통과).
3. **배포 facts 읽기**: 8곳이 각자 `SELECT facts FROM aip_migrate_meta`를 하고 원시 jsonb를 인덱싱했다. `deployed::read` 한 곳이 모양과 digest를 검사한다(5절).
4. **환경 변수 이름 규칙 중 느슨한 규칙 3벌**: `plain_env_name` 하나. 규칙과 메시지는 그대로다.
5. **worker 설정 해석**: PG와 MySQL의 `Language -> WorkerLang` 변환 두 곳을 `read_extensions` 하나로 합쳤다.
6. **preflight 지원 표 ↔ SUPPORT.md**: 13번(tenant)이 SUPPORT.md에서 조건부로 바뀐 뒤 `preflight.rs`가 제외로 남아 `support_levels_match_the_support_table`이 실패하고 있었다. 표를 조건부로 맞췄다.

7. **서버 시작 검증 ↔ preflight(668faea4)**: `server.rs listen`과 `preflight::static_infrastructure`가 trigger, job policy, file policy, file scan을 각자 검증했다. 이제 `server::static_infrastructure_problems` 한 함수다. `listen`은 첫 문제에서 멈추고(순서 동일) preflight는 전부 보고한다. 복사본이 어긋나 있었다: 서버는 버킷을 "kind가 job이고 access가 true인 operation이 선언"했을 때만 받는데 preflight는 어떤 operation이든 이름만 있으면 받았고, preflight는 `scan.settings.problem()` 검사를 빠뜨렸다. 둘 다 서버 기준으로 맞췄다. 서버·preflight가 같은 말을 하는지 `crates/aip-cli/tests/preflight.rs` 6단계(선언되지 않은 버킷의 file policy)가 확인한다.
8. **"job 선언 여부" 판정**: `spike-v1-fixture::jobs`(`declares_jobs`, `job_holds`, `job_holds_domain`)로 모았다. 대체한 곳: `durable.rs`(`enabled`, `allowed`, `declares_message_access`), `triggers.rs`, `messaging_transport.rs`, `sqlgen.rs`, `mysql_service.rs`, `mysql_jobs.rs`(`declares`, `exposes`), preflight의 job 필요 검사. 검사기는 job의 `access`를 항상 `{"<domain>.<name>": true}`로 쓰므로 "키가 있다"와 "값이 true다"를 구분하던 두 표현이 같은 집합이다(단위 시험으로 고정). spike 쪽 변경은 각 본문을 한 줄 위임으로 바꾼 것뿐이다. 남은 `kind == "job"` 비교(`compatibility.rs` 닫힘 함수, `python.rs`, `durable.rs` 결과 처리, `server.rs:1245`)는 "정의가 job을 선언했는가"가 아니라 operation 하나를 분류하는 것이어서 두었다.
9. **엄격한 env 이름 규칙 두 벌**: `secrets.rs::valid_name`과 `lib.rs::valid_env_name`은 같은 집합(대문자·숫자·`_`, 숫자로 시작 안 함, ≤128)이었다. 하나를 다른 하나의 호출로 바꿨다. 허용 집합은 시험으로 고정했다.

남긴 부채(이유 포함):

| 중복 | 위치 | 왜 안 건드렸나 |
| --- | --- | --- |
| 환경 변수 이름: 엄격한 규칙(`valid_env_name`)과 느슨한 규칙 둘(`plain_env_name`, KEK env 검사)이 공존 | lib.rs, encryption_runtime.rs | 메인 결정: 현 상태 유지. 허용 차이는 아래 표 |
| `id_kind`가 알 수 없는 resource에 `bigint`를 조용히 돌려줌 | spike-v2-read `id_wire.rs` | 입력은 이미 검증된 facts이고 spike 쪽이다. 경계 검증(5절)이 먼저 막는다 |
| MySQL 서비스의 `mysql_tenancy.rs:210`이 marker facts를 직접 읽음 | mysql_tenancy.rs | MySQL은 `mysql_adopt`가 digest를 이미 검증한다. `deployed::read`는 PG 전용 SQL이다 |
| `serve`의 종료 select 꼬리(PG, MySQL) | 두 `serve` | PG 쪽은 broker worker 분기가 있어 합치면 `cfg` 조합이 늘어난다. 이득이 작다고 판단했다 |

환경 변수 이름 규칙 비교(메인 결정에 따라 통일하지 않고 차이만 기록한다):

| 규칙 | 위치 | 쓰이는 곳 | 소문자 | 첫 글자 숫자 | 길이 |
| --- | --- | --- | --- | --- | --- |
| `valid_env_name`(= `secrets::valid_name`) | lib.rs | worker `mongo/redis.uri_env`, worker `environment` 키, secret provider 매핑 이름 | 불가 | 불가(`_` 가능) | ≤128 |
| `plain_env_name` | lib.rs | `database_url_env`, `migrate_database_url_env`, `database_adapter_env` | 가능 | 가능 | 제한 없음 |
| KEK env 검사 | encryption_runtime.rs:130 | `encryption` KEK env 이름 | 가능 | 가능 | ≤128 |

같은 이름을 두 곳에 쓰면 한쪽만 통과할 수 있다(예: `my_db_url`은 DB URL 설정으로는 되고 worker 환경 키로는 안 된다). 1.0 이후 하나로 모을 때는 기존 설정이 깨지지 않는지 먼저 확인해야 한다 `확인 필요`.

## 5. 경계 검증: 배포 facts

### 원래 문제와 재현

`principal`, `jobs`, `privacy`, `tenancy`, `delegation`, `rollout`과 preflight 범위 검사는 `aip_migrate_meta.facts`를 직접 읽고 `facts["resources"][...]`처럼 인덱싱했다. marker가 검사기가 만든 모양이 아니면 조회는 모두 null이 되어 기본값으로 계속됐다. digest를 검증하는 곳은 `encryption_runtime::load_verified_facts`뿐이었다.

재현(`crates/aip-cli/tests/deployed_facts.rs`, 수정 전 실패): `init` 뒤 marker facts를 `{}`, `null`, `[]`, `{"resources":[]}`(digest는 일치)로 바꾸거나 digest만 다르게 바꾼다. 수정 전 `principal bind`는 `{"code":"PRINCIPAL_FAILED","message":"actor 존재·매핑 테이블·DB 권한을 확인해야 함"}`로 응답해 실제 원인과 무관한 점검을 안내했다.

정직한 한계: **조용히 성공하는 경로는 찾지 못했다.** 결함은 오진과 검증 없는 신뢰다(예: facts가 `{}`면 `jobs list`는 `same_deployment=false`로 보이고 `jobs retry`는 `WIRE.DEPLOYMENT_CHANGED`로 끝난다).

### 변경

`deployed.rs::read`는 facts가 검사기가 내는 모양(`resources`의 각 항목이 `fields`를 가짐, `operations`는 없거나 객체의 객체, `actor`는 없음·null·문자열, `actorMode`는 없음·`"principal"`)이고 `facts_digest`와 일치할 때만 돌려준다. 아니면 호출한 명령의 코드로 `reason: DEPLOYMENT_FACTS_INVALID`와 원인을 낸다. 읽을 수 없으면(`aip init` 전) 이전 메시지를 그대로 낸다. 전체 타입화는 하지 않았다.

정직한 고지: `delegation`, `privacy`, `rollout` CLI 시험의 가짜 marker 표에 `facts_digest` 열이 없었다. 실제 표에는 `NOT NULL`이므로 시험 fixture를 실제 모양에 맞추고 일치하는 digest를 넣었다. 검사를 느슨하게 한 것은 아니다.

## 6. 시험과 실행 결과

| 명령 | 결과 |
| --- | --- |
| `cargo test -p aip-service --lib` | 105 passed(작업 시작 시 99) |
| spike-v6 `cargo test --lib` 230, `--test configured_server` 4, `graceful_shutdown` 5, `triggers` 3, `trigger_guard` 1, `file_policy` 1, `message_handlers` 1 | passed |
| spike-v5 `legacy_fingerprint_golden` | 1 passed(출력 불변) |
| `cargo test -p aip-service --lib --features mysql`(812db530 시점) | 111 passed, 1 failed. 실패: `mysql_service::tests::optional_adapter_combinations_...`는 Mongo fixture 환경 변수가 없어 실패하며 수정 전 트리에서도 같다(환경 문제) |
| `cargo test -p aip-cli` `preflight` | 10 passed |
| 같은 방법 `service_flow` 13, `service_boundaries` 5, `help_commands` 2, `codes` 11, `error_codes` 6, `deployed_facts` 1, `adoption_flow` 1, `http_blackbox` 1, `least_privilege` 1, `migration_scenarios` 5, `operator_audit_cli` 2 | 모두 passed |
| `cargo test -p aip-service --test` `audit_cli`, `delegation_cli`, `jobs_cli`, `privacy_cli`, `tenancy_cli`, `rollout_cli`, `oauth_cli` | 각 1 passed |
| `AIP_BIN=... node product/tests/rollout-gates.test.mjs`, `final-authz-lifecycle.test.mjs` | 1 pass, 10 pass |
| MySQL 8.4(`--features mysql ... -- --ignored --test-threads=1`) `mysql_compat_coexistence` | 2 passed(새 회귀 포함) |
| 같은 방법 `adapter_differential` 1, `mysql_adoption_flow` 3, `mysql_rollout_gates` 1 | passed |
| `cargo build -p aip-service [--features mysql]` | 경고 0 |

`job_effects_cli`의 `an_operator_settles_an_unknown_effect_...`는 DSN 사용자가 superuser `postgres`일 때 `tests/job_effects_cli.rs:388`에서 실패한다(수정 전 트리에서도 같음). 원인 확정: 이 시험의 "원장을 쓸 수 없는 역할은 settle할 수 없다" 단계가 DSN의 `user=runner`를 역할 이름으로 바꿔 제한된 역할을 만드는데, superuser DSN에서는 치환이 일어나지 않아 제한된 역할이 되지 않는다. 비superuser DSN(`user=runner`, `CREATEROLE`, 전용 DB의 소유자)으로 `AIP_TEST_DATABASE_URL`을 바꿔 다시 빌드해 돌리면 `1 passed`다. 제품 결함이 아니라 시험 환경 요구다.

## 7. 커밋

| SHA | 내용 |
| --- | --- |
| 812db530 | 단일 `Adapter`, MariaDB 거부 문구 하나, 명령 표를 시작 gate에서 유도 |
| 9a754209 | `deployed::read`, 재현 시험 `deployed_facts.rs`, fixture 3개 정정 |
| 8ba9cac0 | MySQL 호환 manifest를 listener가 알리는 fingerprint로 고정(`SERVED_SCOPE`), preflight 지원 표 13번 정정 |
| 31a6d9b3 | `configuration_with_mode` 분해, `plain_env_name`, 단위 시험 2개(거부 11건, 경로 고정) |
| 7d97e547 | `read_extensions` |
| 668faea4 | 서버 시작 검증을 `server::static_infrastructure_problems`로 내고 preflight가 그것을 사용, 파리티 시험 |
| 4da2499d | `spike-v1-fixture::jobs`로 "job 선언 여부" 판정 통합, 엄격한 env 이름 규칙 단일화 |

모두 `main`에 푸시했다. 기능 이득 요약: 설정 규칙을 파일 없이 시험할 수 있고(수정 전 규칙 시험은 임시 디렉터리에 JSON을 써야 했다), adapter와 명령 표가 한 규칙에서 나오며, 운영 명령 8곳이 같은 문으로 marker를 검증한다.

## 8. 남은 일과 결정 필요

- (메인 결정) `PROTOCOL_VERSION` 이동은 1.0 이후, 환경 변수 규칙은 현 상태 유지(위 표). 아래 첫 항목은 근거로 남긴다.
- `PROTOCOL_VERSION`은 PoC crate `crates/aip-contract`가 정의하고 `product/tools/version.mjs`가 그 파일을 정규식으로 읽어 출시 도구의 기준으로 쓴다. TS·Python SDK에는 복사본이 있다. 제품이 PoC crate에 이 상수 하나로 묶여 있다. 옮기면 출시 도구가 깨진다. 권장: 1.0 뒤 `product` 쪽 한 파일로 옮기고 도구와 SDK가 그것을 읽게 한다(이번엔 변경하지 않음).
- 미실행: Linux 전용 workflow(필요하지 않아 실행하지 않음), `legacy_fingerprint_golden`(spike-v5-sdk를 건드리지 않아 실행하지 않음).
