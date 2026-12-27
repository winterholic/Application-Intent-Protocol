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
| A4 | `.github/workflows/ops-gaps.yml` run 52053737048 (a1251b5a) | `service-postgres-17`의 toxiproxy 단계 5건 모두 `listen tcp 127.0.0.1:55660: bind: address already in use`로 실패. 다른 job은 성공. | 미해결 CI 실패 (FINAL-15) |
| A5 | CI | a1251b5a: Verify 52053734922·release gate 52053673549·macOS 52053738974 success. c65ed60f 이후 변경에는 적용하지 않는다. | 근거 경계 |

## 작업 트랙과 소유권

동일 파일 동시 수정을 피하려고 트랙마다 소유 경로를 둔다. 공유 경로(이 장부, `product/SUPPORT.md`, 체크리스트)는 메인 에이전트만 고친다. 트랙 증거는 `evidence/FINAL-XX-*.md`에 쓴다.

| 트랙 | 항목 | 담당 | 소유 경로(주) | 상태 |
| --- | --- | --- | --- | --- |
| A 계약 | FINAL-01, FINAL-02 | 서브에이전트 A(완료) | `spikes/spike-v5-sdk/src/{lib,public_catalog,compatibility*}.rs` 신규 canonical 모듈, 계약 golden | IN_PROGRESS |
| B 운영 수명 | FINAL-06, FINAL-07, FINAL-15(toxiproxy) | 서브에이전트 B | `spikes/spike-v6-transport/src/{server,pool,tenancy}.rs`, `product/tests/ops09-*`, `ops-gaps.yml` | IN_PROGRESS |
| C 권한·조합 | FINAL-05, FINAL-09 | 서브에이전트 C | `product/tests/final-*`, 권한 결함 수정 시 해당 모듈(B 소유 파일 제외) | IN_PROGRESS |
| D SDK·DX | FINAL-10, FINAL-12, FINAL-14 | 서브에이전트 D | `spikes/spike-v5-sdk/src/python.rs`, `product/python/`, TS 런타임, 템플릿·예제 | IN_PROGRESS |
| E 배포·마이그레이션 | FINAL-04, FINAL-08, FINAL-11 | 서브에이전트 E | `crates/aip-cli/src/main.rs`, `crates/aip-migrate/`, preflight 모듈 | IN_PROGRESS |
| F 매트릭스·독립 검증 | FINAL-16, FINAL-17 | 서브에이전트 F(+독립 구현자) | `plan-docs/final-1.0/matrix/`, `verification/final-1.0/` | IN_PROGRESS |
| G 확장 ABI | FINAL-13 | 서브에이전트 G | `spikes/spike-v4-worker/`, worker 런타임, `product/{EXECUTION,MANAGED-EXECUTION}.md`, ABI 문서 | IN_PROGRESS |
| 후속 | FINAL-03 | 메인 배정 예정(트랙 A..E 통합 후) | 대형 모듈 분리, 중복 판단 제거 | TODO |
| 통합 | FINAL-18 | 메인 | 고정 SHA RC 검증 | TODO |

## 항목 상태

| ID | 제목 | 상태 | 근거·SHA | 남은 일 |
| --- | --- | --- | --- | --- |
| FINAL-01 | 언어 독립 계약 정본·Fingerprint | DONE(1.0 범위) | `canonical.rs`, `catalog/diff --canonical`, `/capabilities.canonicalContractFingerprint`(선택 필드) 4f929d82·cd0a021f·68a26234. 메인 재실행: a69234b8 spike-v5-sdk `passed 124 failed 0`, 3a05b5f8 v6 `capabilities_canonical`·`wire_value_parity`·`create_time_url_http` 각 1 passed (PG17) | 결정: 1.x 동안 기존 지문 유지, 정본 교체는 protocol 2.0 후보(job `contract_digest` 멱등 키 때문) |
| FINAL-02 | 선언·타입·Wire 호환 | DONE(1.0 범위) | 값 169개 서버·TS·Python 대조 불일치 0, 언어 호환 골든, 오류 코드 142개 고정 b5e71318·3957d6c6·cc4e7359 | 제한: TS create Time·Url `never`(SDK.md 기록, 고치면 정의 6개 지문 변경). MySQL 값 대조 미실행 |
| FINAL-03 | 아키텍처·책임 정리 | TODO | | |
| FINAL-04 | 통합 배포 사전 검사 | IN_PROGRESS | `aip service preflight` + 공유 지원 표 ed902e76 (에이전트 실행: preflight 9 passed 등) | 메인 재실행 전. 후속: workers 없는 job 경고, MySQL 지문 결함 수정 진행 중 |
| FINAL-05 | 권한 불변 조건 전 경로 | IN_PROGRESS | | |
| FINAL-06 | Graceful shutdown | IN_PROGRESS | A3 | |
| FINAL-07 | Pool·Deadline·Backpressure | IN_PROGRESS | A2 | |
| FINAL-08 | Migration·버전 공존 | IN_PROGRESS | CLI+PG17 이행 시나리오 5개 51819281, OPERATIONS.md 지원/거부 범위 | 메인 재실행 전. 한계: Int·Decimal 범위 추가는 기존 행 소급 검사 안 함 |
| FINAL-09 | 기능 조합·업무 실행 | IN_PROGRESS | | |
| FINAL-10 | TS/Python SDK | IN_PROGRESS | | |
| FINAL-11 | DB 어댑터 공통 의미 | IN_PROGRESS | PG/MySQL differential `141a9e99`, LIMITS.md E12. 결함: MySQL 서버가 workers 없을 때 gen 지문과 다른 지문 광고 | 결함 수정 승인(지문 정의 불변, PG와 같은 선택), 진행 중 |
| FINAL-12 | DX·AI-native | IN_PROGRESS | | |
| FINAL-13 | 확장 ABI·관리형 실행 수명 | IN_PROGRESS | 결함: 모르는 worker frame을 조용히 건너뜀 → fail closed 976b6c03. `product/EXTENSION-ABI.md`, `spec/extension-abi.frames.json` 1f6af235. Linux run 52064703001 FINAL-13 단계 success | 결정 채택: 안정 14개 표면, ABI 1 지원은 두 minor와 6개월 중 긴 쪽, Node/Python 철자 통일은 ABI 2, mongo/redis/stream/model/webhooks 실험적. 남음: run 전체 결론, SUPPORT.md 16 갱신 |
| FINAL-14 | 패키징·설치·템플릿 | IN_PROGRESS | | |
| FINAL-15 | 장시간 혼합 부하·장애 복구 | IN_PROGRESS | A4 | |
| FINAL-16 | 독립 범용성 검증 | IN_PROGRESS | | |
| FINAL-17 | 기능 매트릭스·지원 범위 재평가 | IN_PROGRESS | | |
| FINAL-18 | 1.0 RC 검증 | TODO | | RELEASE_BLOCKED 유지 |

## 실행 환경 규칙

- Rust: 트랙별 `CARGO_TARGET_DIR=/Volumes/Backup/projects/aip/aip-target-final-<트랙>`, `CARGO_INCREMENTAL=0`.
- 임시 PostgreSQL 17/MySQL은 트랙별 포트(A 5571x, B 5572x, C 5573x, D 5574x, E 5575x, F 5576x, G 5577x)와 고유 데이터 디렉터리를 쓰고 끝나면 지운다.
- Linux 전용 검증은 `gh workflow run <wf>.yml --ref main`으로 개별 워크플로만 실행한다. release-candidate·release는 FINAL-18에서만, 메인이 실행한다.
- push는 origin/main rebase 후 fast-forward만. force push 금지.

## 변경 기록

- 2026-12-27: 장부 생성, 사전 감사 A1..A5 기록, 트랙 A..F 배정.
- 2026-12-27: 트랙 A 완료(메인 재검증), E·G 1차 보고 반영. 결정 기록: 지문 1.x 유지, MySQL 지문 결함 수정 승인, ABI 등급 추천안 채택.
