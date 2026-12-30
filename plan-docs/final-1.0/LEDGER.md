# AIP 1.0 최종 고도화 장부 (FINAL-01..18)

기준 SHA: `c65ed60fb72e93cdf99e098638e2f751535154f8` (2026-12-27 감사 시작).
상위 장부: [framework completeness checklist](../backend-capability/framework-completeness-checklist-2026-12-06.md) (126 항목). 이 장부는 그 체크리스트를 대체하지 않고, 1.0 출시 전 마지막 구조·통합 작업만 다룬다.
상태 값: `TODO` · `IN_PROGRESS` · `BLOCKED_DECISION` · `BLOCKED_ENV` · `DONE`(§완료 규칙 충족) · `DEFERRED`.

## 완료 규칙

DONE은 다음을 모두 갖춰야 한다: 코드 또는 설계 산출물, 원래 문제와 개선 방향, 회귀 확인, 수용 조건에 맞는 실제 실행 결과(명령과 원시 출력 일부), 지원 범위 기록, 메인 에이전트 검토 또는 독립 검증, 검증 SHA.
DONE이 아닌 것: 실행하지 않은 테스트, mock 성공을 실제 provider 성공으로 센 것, 내부 Store 호출을 제품 runtime 성공으로 센 것, 문서·체크리스트 상태만 바꾼 것, 검사 완화·skip·timeout 증가로 통과시킨 것, 이전 SHA의 결과.

## 사전 감사에서 확인한 사실 (c65ed60f)

| # | 위치 | 사실 | 분류 |
| --- | --- | --- | --- |
| A1 | `spikes/spike-v5-sdk/src/lib.rs` `fingerprint_of` | 계약 지문 = 생성된 TypeScript 모듈 문자열의 SHA-256. 코드 생성 표현이 바뀌면 의미가 같아도 지문이 바뀐다. | 구조적 결함 (FINAL-01) |
| A2 | `spikes/spike-v6-transport/src/pool.rs` `acquire_inner` | checkout과 connect에는 `timeout_at(deadline)`이 있으나 `tenancy::apply_to`(DB 왕복)는 deadline 밖에서 실행된다. 실패 시 연결은 폐기된다. | 결함 후보, 재현 필요 (FINAL-07) |
| A3 | `spikes/spike-v6-transport/src/server.rs` 서버 task | 종료 시 `drop(listener)` 직후 `requests.shutdown()`·`background.shutdown()`으로 진행 중 요청과 worker를 즉시 abort한다. drain·readiness 전환이 없다. | 결함 (FINAL-06) |
| A4 | `.github/workflows/ops-gaps.yml` run 52053737048 (a1251b5a) | `service-postgres-17`의 toxiproxy 단계 5건 모두 `listen tcp 127.0.0.1:55660: bind: address already in use`로 실패. 다른 job은 성공. | 해결 b98e35ef, run 52069125883 success |
| A5 | CI | a1251b5a: Verify 52053734922·release gate 52053673549·macOS 52053738974 success. c65ed60f 이후 변경에는 적용하지 않는다. | 근거 경계 |

## 통합 중 메인이 찾은 문제

| # | 내용 | 처리 |
| --- | --- | --- |
| M1 | preflight 기동 경고가 listening 줄 뒤에 나가 시험이 경고 전에 프로세스를 끝내는 경합 | 6109589f, `preflight` 10 passed ×3 |
| M2 | Verify 엔진 clippy: `spike-v5-sdk` 시험의 type_complexity 2건(Verify 52064687139 실패 원인 계열) | 882f8d1e, 엔진 clippy 7개·workspace·service·poc·mysql·crypto clippy와 fmt 로컬 통과(62657579 기준 + 수정) |
| M3 | object-storage 공백 게이트: PDF fixture xref 줄(형식상 끝 공백)과 convert 시험 한 줄 | 882f8d1e, `*.pdf binary`, `git diff --check 921d3396...HEAD` 0줄 |
| M4 | `plan-docs/backend-capability/` 스냅샷 보고서 시험 3개(current-capability-scope-report, g07-capability-measurement, coverage-evidence-report 1건) 실패 | c65ed60f에서도 실패하는 기존 문제, CI 게이트 밖. 체크리스트 해시를 고정한 과거 스냅샷이라 갱신 여부는 FINAL-17 체크리스트 재분류 때 결정 |

## 작업 트랙과 소유권

동일 파일 동시 수정을 피하려고 트랙마다 소유 경로를 둔다. 공유 경로(이 장부, `product/SUPPORT.md`, 체크리스트)는 메인 에이전트만 고친다. 트랙 증거는 `evidence/FINAL-XX-*.md`에 쓴다.

| 트랙 | 항목 | 담당 | 소유 경로(주) | 상태 |
| --- | --- | --- | --- | --- |
| A 계약 | FINAL-01, FINAL-02 | 서브에이전트 A(완료) | `spikes/spike-v5-sdk/src/{lib,public_catalog,compatibility*}.rs` 신규 canonical 모듈, 계약 golden | IN_PROGRESS |
| B 운영 수명 | FINAL-06, FINAL-07, FINAL-15(toxiproxy) | 서브에이전트 B | `spikes/spike-v6-transport/src/{server,pool,tenancy}.rs`, `product/tests/ops09-*`, `ops-gaps.yml` | IN_PROGRESS |
| C 권한·조합 | FINAL-05, FINAL-09 | 서브에이전트 C(완료) | `product/tests/final-*`, 권한 결함 수정 시 해당 모듈(B 소유 파일 제외) | IN_PROGRESS |
| D SDK·DX | FINAL-10, FINAL-12, FINAL-14 | 서브에이전트 D(완료) | `spikes/spike-v5-sdk/src/python.rs`, `product/python/`, TS 런타임, 템플릿·예제 | IN_PROGRESS |
| E 배포·마이그레이션 | FINAL-04, FINAL-08, FINAL-11 | 서브에이전트 E(완료) | `crates/aip-cli/src/main.rs`, `crates/aip-migrate/`, preflight 모듈 | IN_PROGRESS |
| F 매트릭스·독립 검증 | FINAL-16, FINAL-17 | 서브에이전트 F(완료) + 독립 구현자(진행) | `plan-docs/final-1.0/matrix/`, `verification/final-1.0/` | IN_PROGRESS |
| J 패키징·플랫폼 | FINAL-14 2차 | 서브에이전트 J(완료) | Docker, 플랫폼 workflow, 오프라인 wheel, 설치 절차 | IN_PROGRESS |
| K 부하 중 간헐 실패 | FINAL-15 | 서브에이전트 K(완료) | `mysql_managed_jobs` 등 부하 중 실패 원인 | IN_PROGRESS |
| L RC 준비 | FINAL-18 | 서브에이전트 L(완료) | 필수 job 표, 로컬 release-gate, 새 시험 CI 편입, RELEASE 문서 대조 | IN_PROGRESS |
| N RC 구성 결정 | FINAL-18 | 서브에이전트 N(완료) | Python 버전 정합·worker 3.11 진단, exec-resources·user-oauth RC 편입, 툴체인 고정, release/** 자동 실행 제거 | IN_PROGRESS |
| M 세트 2 후속 결함 | FINAL-16 후속 | 서브에이전트 M(완료) | set2 evidence 1~7, 게이트웨이 조합 문서 | IN_PROGRESS |
| I 독립 시험 결함 | FINAL-16 후속 | 서브에이전트 I(완료) | 구현자 보고 결함 11건 검증·수정(`FINAL-16-gap-fixes.md`) | IN_PROGRESS |
| G 확장 ABI | FINAL-13 | 서브에이전트 G(완료) | `spikes/spike-v4-worker/`, worker 런타임, `product/{EXECUTION,MANAGED-EXECUTION}.md`, ABI 문서 | IN_PROGRESS |
| H 아키텍처 | FINAL-03 | 서브에이전트 H(완료) | `crates/aip-service/` 조립·설정·facts 경계 (B·C 소유 spike-v6 파일 제외) | IN_PROGRESS |
| 통합 | FINAL-18 | 메인 | 고정 SHA RC 검증 | TODO |

## 항목 상태

| ID | 제목 | 상태 | 근거·SHA | 남은 일 |
| --- | --- | --- | --- | --- |
| FINAL-01 | 언어 독립 계약 정본·Fingerprint | DONE(1.0 범위) | `canonical.rs`, `catalog/diff --canonical`, `/capabilities.canonicalContractFingerprint`(선택 필드) 4f929d82·cd0a021f·68a26234. 메인 재실행: a69234b8 spike-v5-sdk `passed 124 failed 0`, 3a05b5f8 v6 `capabilities_canonical`·`wire_value_parity`·`create_time_url_http` 각 1 passed (PG17) | 결정: 1.x 동안 기존 지문 유지, 정본 교체는 protocol 2.0 후보(job `contract_digest` 멱등 키 때문) |
| FINAL-02 | 선언·타입·Wire 호환 | DONE(1.0 범위) | 값 169개 서버·TS·Python 대조 불일치 0, 언어 호환 골든, 오류 코드 142개 고정 b5e71318·3957d6c6·cc4e7359 | 제한: TS create Time·Url `never`(SDK.md 기록, 고치면 정의 6개 지문 변경). MySQL 값 대조 미실행 |
| FINAL-03 | 아키텍처·책임 정리 | DONE(1.0 범위) | 의존 그래프·제품/PoC 구분표·책임 지도(`FINAL-03-architecture.md`). 통합: adapter 판정 11곳·MariaDB 거부 4곳 `adapter.rs` 812db530, 배포 facts 8곳 digest 검증 `deployed.rs` 9a754209, MySQL manifest scope 결함 8ba9cac0, 설정 parse/validate/gate 분해 31a6d9b3, worker 설정 해석 7d97e547, 서버·preflight 기반 시설 검증 하나로(복사본이 실제로 어긋나 있던 것 수정) 668faea4, job 선언 판정 7곳 하나로 4da2499d. 메인 재실행 9614f098: aip-service lib 105, preflight 10, service_flow 13, deployed_facts 1, triggers 3, configured_server 4, legacy_fingerprint_golden 1 passed | 1.0 이후: PROTOCOL_VERSION 이동, env 이름 규칙 세 벌 통합, `mysql_tenancy.rs` marker 직접 읽기. 관찰: `mysql_managed_jobs`가 다른 cargo와 겹쳐 돌 때 2회 실패(단독 12 pass), CI에서 재확인 |
| FINAL-04 | 통합 배포 사전 검사 | DONE(1.0 범위) | `aip service preflight`(JSON, 기능별 선언·빌드·어댑터·설정·지원 행·해결 방향), 지원 표 하나를 serve와 공유 ed902e76, `--live` Int 범위 밖 기존 행 경고·workers 없음 기동 경고 ed0237a1. 메인 수정: 기동 경고를 listening 줄 앞으로(경합 실패 재현 후) 6109589f. 메인 재실행 6109589f: `preflight` 10 passed ×3, `service` 14 passed | `--live`는 PostgreSQL 한정, 인프라 schema 존재 확인은 안 함 |
| FINAL-05 | 권한 불변 조건 전 경로 | DONE(1.0 범위) | 실행 경로 10×시나리오 4 표, 재현된 우회 없음, 빈 칸 회귀 추가 a623df6a·47039243·31a81c12·02a2721a·be42f894·e470ec63, 증거 `FINAL-05-authz-matrix.md`. Linux run 52065010763 success. 메인 재실행 0b847b96: final-authz 2파일 포함 17 pass(PG17), `encryption-served` 8 pass 1 skip(Vault). SUPPORT.md 13·12·16·암호화 행 재정합 0301a2d9 | 결정 채택: 이벤트·파일 접근은 owner·revocation generation 기준 유지(구독 ACL은 1.0 밖, 한계 명시), Socket.IO는 다음 프레임에서 거절·종료(능동 종료 없음, 문서화). MySQL 열 미실행 |
| FINAL-06 | Graceful shutdown | DONE(1.0 범위) | 결함 재현(진행 중 요청 연결 끊김, job RUNNING 중단) 후 bounded drain f2a81b38: `/ready` 503 draining, 수락·claim 중단, grace(`limits.shutdown_grace_ms` 기본 15000) 내 완료, 초과 시 abort·lease 만료 후 인수, 장기 realtime 먼저 닫음, pool 종료. OPERATIONS.md 보장 표. CI ops-gaps 52069125883(e3bf1a35) PG·MySQL(Bubblewrap) success. 메인 재실행 319788f7: `graceful_shutdown` 5, `configured_server` 4, `extension_lifetime` 1 passed | 결정: grace 15초 유지, draining body additive 승인, lease 조기 반납·두 번째 SIGTERM은 1.0 이후. 외부 효과 exactly-once 주장 없음 |
| FINAL-07 | Pool·Deadline·Backpressure | DONE(1.0 범위) | A2 재현·수정, 요청 예산 `budget.rs` e3bf1a35. 남은 감사: durable job 경로는 이미 5.00초 typed 오류(회귀 `db_budget_jobs` b674298f), object control은 예산 전 분기로 5초 빈 응답 → deadline-400ms 예산·`validate_owner`·`acquire` 제한, 4.6초 `WIRE.DB_UNAVAILABLE`(`db_budget_objects` 313e0b66). stream setup은 `setup_deadline` 공유로 재현 안 됨. 증거 `FINAL-07-deadline.md` | 한계: MySQL adapter 단계 합산은 지연 proxy 시험 없음(재현 못함, 확인 필요) |
| FINAL-08 | Migration·버전 공존 | DONE(1.0 범위) | CLI+PG17 이행 시나리오 5개 51819281, OPERATIONS.md 지원/거부 범위. 메인 재실행 6109589f: `migration_scenarios` 5 passed | 한계: Int·Decimal 범위 추가는 기존 행 소급 차단 안 함(preflight --live가 Int만 경고), 무중단 대형 변경 범위 밖, 롤백은 백업 복원 |
| FINAL-09 | 기능 조합·업무 실행 | DONE(1.0 범위) | 공식 CLI·설치 SDK·관리형 worker로 다섯 흐름(job→전이→이벤트, 외부 효과→반영→복구, 파일→job→권한 변경, 승인→담당 변경→재시작→재개, 트랜잭션→outbox→전달→중복 방지) da87735c, 증거 `FINAL-09-composition.md`. Linux Bubblewrap 단계 success(52065010763). 메인 재실행 0b847b96: 17 pass | 마찰(결함 아님): effect journal은 5xx도 key에 확정(재시도는 새 key), TS SDK 단독 `create` 없음, 이벤트 payload에 종류 없음. 외부 제공자는 fake |
| FINAL-10 | TS/Python SDK | DONE(1.0 범위) | 생성 Python 타입(읽기 질의·결과·관계·쓰기·upsert·job) 6445fe92, 행 검사 04e24840, wheel+mypy strict 시험 ca8bc487. TS 출력·지문 불변. 메인 재실행 ddf8cf9b: `python_sdk_test`+`read_rows` `Ran 159 OK`, `python-type-rejection` pass 2 skip 2(pyright 없음), mypy 2.4.0 | 결정 채택: 생성 Python 공개 표면 변경 승인. 남음: `aip_sdk` 내부 mypy strict 오류 20개, Linux는 verify.yml에서 |
| FINAL-11 | DB 어댑터 공통 의미 | DONE(1.0 범위, PG 우선) | PG/MySQL differential 요청 46개 141a9e99. 결함 수정: MySQL listener가 workers 없을 때 gen과 다른 지문 광고 → PG와 같은 all-extensions 지문 ed0237a1. 메인 재실행: `adapter_differential` 1 passed(PG17 + MySQL 8.4 컨테이너) | MySQL live preflight, MySQL job·workflow 차등은 후속. MySQL은 정식 지원 범위 밖 유지 |
| FINAL-12 | DX·AI-native | DONE(1.0 범위) | `explain-code` 178개 6979541a, mypy strict e88c146a, 기존 DB 채택 안내 d08291dd. 실제 모델 검증은 FINAL-16 두 세트(공식 문서만으로 업무 규칙 구현, 2단계 변경 6.1분·6.7분). 세트별 공백 수정: 읽기 확장 cause·access 누락 경고·이름 충돌 진단·요구사항→기능 색인(트랙 I), 인증 실패 원인 로그·bad_value 필드 이름·문서 7건·게이트웨이 조합 절(트랙 M) | 한계: 인증 실패 응답은 보안상 일반형(원인은 로그와 developer_diagnostics) |
| FINAL-13 | 확장 ABI·관리형 실행 수명 | DONE(1.0 범위) | 결함: 모르는 worker frame을 조용히 건너뜀 → fail closed 976b6c03. `product/EXTENSION-ABI.md`, `spec/extension-abi.frames.json` 1f6af235. Linux run 52064703001(1f6af235) 전체 success, Bubblewrap 안 `abi_contract` 4·`abi_protocol` 1·Python 6 OK | 결정 채택: 안정 14개 표면, ABI 1 지원은 두 minor와 6개월 중 긴 쪽, 철자 통일은 ABI 2, mongo/redis/stream/model/webhooks 실험적. SUPPORT.md 16은 메인이 반영 |
| FINAL-14 | 패키징·설치·템플릿 | DONE(1.0 범위, 첫 Release 전 항목 제외) | 1차: doc-drift·adopt-existing-db·템플릿 6개·버전 일치 d08291dd·bd421878. 2차 1d1d1e34: Docker arm64 로컬 빌드·기동·read/apply·SIGTERM·재생성 후 멱등 재생, x64 이미지 CI app-packages 52081282339, 플랫폼 ops-gaps 52081279654(ubuntu arm64·macos Intel 포함, b9fcfc84), deploy-checks 52081287581, macOS platform 52082983609(2ee240c1) 모두 success(메인이 run 결론 확인). 오프라인 wheel 두 경로, 로컬 release 묶음으로 설치 절차, check-versions 1.0.0 | 남음: 아카이브 다운로드·attestation(첫 Release 후), release.yml build-cli의 glibc 상한(FINAL-18), Intel macOS worker sandbox 미확인 |
| FINAL-15 | 장시간 혼합 부하·장애 복구 | DONE(1.0 범위) | A4 b98e35ef. retention 상한 결함(tombstone 포함 → 하루 약 322 job/principal) 수정·`limits.jobs_retained` 05d03214, MySQL owner 인덱스·교착 재시도, 57P01 → DB_UNAVAILABLE 31aebbd0. 부하 중 간헐 실패는 시험 결함 2종·외부 SIGTERM(d26a4aa5, `stop_cause` 로그). long-soak: 52083262543(b674298f) MySQL PASS·PG FAIL 1건(57P01), 수정 뒤 52109438384(RC SHA 7262182b) PostgreSQL PASS: 190분, fault 37, 294,118 시도 중 예기치 않은 코드 0, 창 밖 논리 실패 0, 창 안 실패 0.62%, read p99 39ms·write p99 107ms, job 22,933 전부 성공·중복 0, RSS +292KiB, DB 연결 최대 22 | 한계: 수정 뒤 MySQL soak는 이전 run(PASS) 기준, 정리 훑기 인덱스 없음(수백만 행 이후), 기존 MySQL 배포는 adopt-external --apply 재실행 필요 |
| FINAL-16 | 독립 범용성 검증 | DONE(1.0 범위) | set1 30/30(재실행), set2 34/36 → 2단계 42/46(1 skip), 실패는 구현자 오류 1·키트 모호성 2. 두 세트 모두 HTTP 계약 표면(맞춤 REST, 다중 인증, 동기 웹훅 응답, 업무 규격 외부 발송, 시험 초기화)은 게이트웨이가 필요 → 1.0에서 '외부 게이트웨이 조합'으로 명시(OPERATIONS.md 절 05665b0a). 증거 `FINAL-16-independent-set1.md`, `-set2.md`, `-gap-fixes.md`, `-set2-gap-fixes.md` | 1.0 밖: `expose create internal`, 대기 worker 풀, 1초 미만 재시도·지정 멱등 키, 권한 상승 ctx.actor |
| FINAL-17 | 기능 매트릭스·지원 범위 재평가 | DONE(1.0 범위) | `matrix/feature-matrix.md`, `matrix/support-proposal.md`, 방법 `evidence/FINAL-17-matrix-method.md` 62657579(평가 SHA 8eef020f). 126개: 분류1 42·2 41·3 7·4 6·5 6·6 18·7 6·8 0. 반영: SUPPORT.md 재정합 0301a2d9, 체크리스트 재분류 절(DONE 37개 범위 한정·비지원 명시, 상태 값은 보존) | 매트릭스의 CI 근거는 FINAL-18 RC SHA로 갱신 필요 |
| FINAL-18 | 1.0 RC 검증 | DONE(RC 통과, 출시 승인 아님) | 후보 7262182b, release-candidate 52109405033 시도 3 success(37 job: 36 success, 이름 허용 skip 1). 시도 1·2 실패는 macOS hosted runner 미배정 취소. 같은 SHA PG long-soak 52109438384 PASS. 증거 `FINAL-18-rc.md`, 준비 `FINAL-18-rc-prep.md` | RELEASE_BLOCKED 유지. 첫 Release 아카이브·attestation·release.yml build-cli 미실행 |

## 실행 환경 규칙

- Rust: 트랙별 `CARGO_TARGET_DIR=/Volumes/Backup/projects/aip/aip-target-final-<트랙>`, `CARGO_INCREMENTAL=0`.
- 임시 PostgreSQL 17/MySQL은 트랙별 포트(A 5571x, B 5572x, C 5573x, D 5574x, E 5575x, F 5576x, G 5577x)와 고유 데이터 디렉터리를 쓰고 끝나면 지운다.
- Linux 전용 검증은 `gh workflow run <wf>.yml --ref main`으로 개별 워크플로만 실행한다. release-candidate·release는 FINAL-18에서만, 메인이 실행한다.
- push는 origin/main rebase 후 fast-forward만. force push 금지.

## 변경 기록

- 2026-12-27: 장부 생성, 사전 감사 A1..A5 기록, 트랙 A..F 배정.
- 2026-12-27: 트랙 A 완료(메인 재검증), E·G 1차 보고 반영. 결정 기록: 지문 1.x 유지, MySQL 지문 결함 수정 승인, ABI 등급 추천안 채택.
- 2026-12-27: 트랙 D·G 완료 반영(메인 재검증). 주의: 로컬 검증은 최신 바이너리를 `AIP_BIN`/`CARGO_TARGET_DIR`로 지정해야 한다. 오래된 `target/debug/aip`는 거짓 실패를 낸다.
- 2026-12-27: 트랙 E 완료(메인 재검증, 기동 경고 경합 수정 6109589f), D 후속(e88c146a, 6979541a) 반영.
- 2026-12-27: 트랙 F 완료 반영, FINAL-16 독립 구현자 착수, 통합 문제 M1..M4 기록.
- 2026-12-27: 트랙 C 완료(메인 재검증), SUPPORT.md 재정합 0301a2d9(지원 11, 조건부 8, 제외 0).
- 2026-12-27: 트랙 B·H 1차 완료 반영(메인 재검증). 사고: 공유 scratchpad env.sh 덮어쓰기와 git stash 공유(worktree 간)로 트랙 간 변경·DB가 잠시 섞임, 각 트랙이 전용 env로 재검증 후 push.
- 2026-12-27: FINAL-16 set1 1단계 채점, 트랙 I(구현자 보고 결함 검증·수정) 착수.
- 2026-12-27: 트랙 H 완료(메인 재검증 9614f098). `job_effects_cli` 실패는 superuser DSN 환경 요구로 확정(비superuser 역할로 1 passed).
- 2026-12-27: 컴퓨터 정지로 트랙 B·I 중단, 미커밋 작업 보존 상태로 재개. 트랙 J·K·L 추가.
- 2026-12-27: 트랙 I 완료(메인 재검증 78145819: extension_actor·write_call_limit·read_extension_diagnostics 각 1, preflight 11, abi 4+1, doc-drift 7 통과), 트랙 J 완료. FINAL-16 set2 재검증 착수(바이너리 78145819).
- 2026-12-27: FINAL-16 세트 2 완료(08c3252f): 1단계 34/36, 2단계 42/46(1 skip). 실패 3건은 구현자 오류 1·키트 모호성 2. HTTP 계약 표면 우회가 두 세트에 공통. 트랙 M 투입.
- 2026-12-27: 트랙 M 완료(c851e00d 인증 실패 원인을 로그 cause에, bad_value 필드 이름; 05665b0a refIds 공개 참조만 window partition, 게이트웨이 조합 절; 8840302e 증거). 메인 재검증 8840302e: final16-set2-gaps+doc-drift 14, 지문 golden 14+1, MySQL 8.4 live mysql_read_http 1·mysql_window_read 1·mysql_write_http 21 통과. 결정: `expose create internal`은 1.0 밖(접점 15곳 안팎, 누락 시 공개 create 노출 위험). refIds window partition은 기존 지문 불변·받아들이는 정의만 늘어 유지.
- 2026-12-27: 트랙 L 완료(19ebdb4f RC에 ops-gaps·adapter_differential·migration-large·pyright 필수 편입, pipefail 구멍, bedf11fd·6a28382f·29d54d17·beef74ba main 결함 6건, c6f36a7b 증거·RELEASE 문서 정정). 로컬 release-gate beef74ba ALL STEPS PASSED(Rust 2825/0/50 ignored, Node 797/0). 결정(메인): Python은 SDK 3.9+·worker 3.11+로 문서 정정(실제 요구와 일치시키는 정정), exec-resources·user-oauth RC 편입, RC 동안 툴체인 고정, release/** 자동 RC 제거 → 트랙 N.
- 2026-12-27: 트랙 K 완료(d26a4aa5). 제품 결함 없음. 원인: job_claim_order가 worker 기동 순서를 claim 순서로 읽음(부하 6/12 실패→20/20), MySQL 하네스 관리자 UPDATE가 교착 희생(1213 재시도), ops09 connection refused 4건은 외부 SIGTERM. 서비스가 SIGTERM 수신 시 stop_cause 로그를 남기도록 추가. 외부 SIGTERM 4건의 시각(09:03~09:23Z)은 FINAL-16 set2 구현자의 넓은 `pkill -f "aip service serve"` 사용 구간(08:52~09:23Z)과 겹친다(발신자 직접 확인은 못함). 메인 재검증 d26a4aa5: job_claim_order 2 passed ×3, mysql 빌드 OK. 운영 규칙: 트랙 지시문에 넓은 pkill 금지를 넣음.
- 2026-12-27: 트랙 B 완료. FINAL-07 남은 감사: job 경로 회귀 b674298f, object control 예산 수정 313e0b66. FINAL-15: retention 상한·`limits.jobs_retained` 05d03214, MySQL owner 인덱스·교착 재시도, 연결 끊김 57P01을 DB_UNAVAILABLE로 31aebbd0. long-soak 52083262543(b674298f, 190분, fault 37): MySQL PASS, PostgreSQL FAIL 1건(57P01→INTERNAL, 31aebbd0으로 수정, soak 이후). 두 backend 중복 효과 0, 장애 후 잔존 0, job 약 2.29만 건씩 전부 성공. 메인 재검증 31aebbd0: commit_unknown_wire 13, connection_loss 1 통과. 결정: 수정 뒤 PG soak를 RC 후보 SHA에서 1회 재실행. 알려진 한계: 정리 훑기 인덱스 없음(수백만 행 이후), 기존 MySQL 배포는 adopt-external --apply 재실행해야 owner 인덱스.
- 2026-12-27: 트랙 N 완료(33566771 Python SDK 3.9+/worker 3.11+와 3.11 미만 시작 거부 진단, 9179ab36 Rust 1.101.0 고정·RC 필수 20개·수동 RC, f19f5031·63f91a32·f97fdfb6 dispatch 중 발견 수리, 2ceb0d27 증거). 결정: v* 태그 자동 RC 제거 유지(출시 경로는 별도 승인), 소스 묶음에 rust-toolchain.toml 포함 7262182b(package 시험 111 통과). FINAL-18 RC 후보 고정 SHA 7262182b: release-candidate run 52109405033, 수정 뒤 PG long-soak(190분) dispatch.
- 2026-12-28: PG long-soak 52109438384 PASS(7262182b). FINAL-07·12·15·16·18 종료. 사용자 결정: main 반영만, 정식 출시 없음, RELEASE_BLOCKED 유지.
