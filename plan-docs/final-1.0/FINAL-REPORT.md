# AIP 1.0 최종 고도화 보고 (FINAL-01..18)

감사 기준 `c65ed60f`에서 시작해 main `0fa95530`까지 진행했다. 커밋 106개, 279개 파일, +26,815/-1,217줄이다. RC 판정 SHA는 `7262182b`이고, 그 뒤 main에는 문서만 들어갔다. **출시 승인이 아니다.** `RELEASE_BLOCKED`는 유지하고, 정식 패키지 이름 확정·태그·registry 게시는 하지 않았다(소유자 결정: main 반영만).

항목별 상태·커밋·run은 [LEDGER.md](LEDGER.md)에 있고, 근거는 [evidence/](evidence/)에 있다.

## 1. 시작 대비 실질 코드 개선

| 영역 | 개선 |
| --- | --- |
| 계약 일관성 | 언어 독립 정본 지문(`canonical.rs`, `catalog/diff --canonical`, `/capabilities.canonicalContractFingerprint` 선택 필드). 기존 지문은 1.x 동안 유지한다(job `contract_digest`가 멱등 키의 일부라서다). 값 169개를 서버·TS·Python에서 대조해 불일치 0. 오류 코드 142개 고정. MySQL listener가 다른 지문을 광고하던 결함 수정 |
| 엔진 정확성 | 모르는 worker frame을 조용히 건너뛰던 것을 fail closed로. 커밋 전 연결 끊김(57P01)이 `INTERNAL`로 나가던 것을 `DB_UNAVAILABLE`로. 읽기 확장 실패의 원인 전달. 값 거절 메시지에 필드 이름 |
| 운영 안정성 | bounded graceful drain(`/ready` 503, `limits.shutdown_grace_ms`). 요청 예산 `budget.rs`: `/apply` 5.6초→5.0초, 쓰기 확장 9.2초→5.0초, object control 빈 응답→4.6초 typed 오류. retained job 상한 결함 수정(tombstone까지 세어 principal당 하루 약 322 job이 한계였다)과 `limits.jobs_retained`. MySQL enqueue 교착(owner 인덱스 없음) 수정. SIGTERM 수신 `stop_cause` 로그 |
| 사전 검사 | `aip service preflight`가 serve와 같은 지원 표를 쓴다. Int 범위 밖 기존 행, workers 없는 job, 확장 `access` 누락, Python worker 3.11 미만을 기동 전에 알린다 |
| DX·AI-native | `explain-code`가 운영 코드 178개를 설명. 인증 실패 원인을 로그와 `developer_diagnostics`에 남긴다(응답은 보안상 일반형). Python SDK 타입 생성과 mypy strict. `ctx.actor`(실험적 ABI), `limits.write_calls`. 요구사항→기능 색인, 게이트웨이 조합 안내, 시험용 토큰 예제 |
| 확장 ABI | stable 14개 표면과 ABI1 지원 창을 `EXTENSION-ABI.md`, `spec/extension-abi.frames.json`으로 고정 |
| 패키징·CI | Rust 1.101.0 고정(`rust-toolchain.toml`과 workflow 36곳이 같은 원천). RC 필수 workflow 20개, 수동 실행만. pipefail 구멍으로 실패를 통과로 처리하던 단계 수정. 소스 묶음에 툴체인 포함 |

## 2. 찾은 구조 결함과 해결 여부

| 결함 | 상태 |
| --- | --- |
| 지문이 생성 TS 텍스트의 SHA라 언어에 묶임 | 정본 지문 병행으로 해결. 교체는 protocol 2.0 후보 |
| adapter 판정 11곳, MariaDB 거부 4곳, 배포 facts 8곳 중복 | `adapter.rs`, `deployed.rs`로 통합 |
| 종료 시 진행 중 요청 끊김, RUNNING job 중단 | bounded drain으로 해결 |
| 단계마다 자기 timeout을 써서 합계가 deadline을 넘음 | 요청 예산으로 해결(MySQL adapter 단계 합산은 재현 못함, 확인 필요) |
| 장기 운영 시 job 상한 고갈 | 해결 |
| 모르는 ABI frame 무시 | fail closed로 해결 |
| 부하 중 간헐 실패 | 제품 결함 아님. 시험 결함 2종 수정, 외부 SIGTERM은 같은 머신의 넓은 pkill 때문으로 추정(발신자 직접 확인 못함) |
| `expose create`에 `internal` 없음 | 미해결, 1.0 밖(접점 15곳 안팎, 하나만 빠져도 공개 create가 열림) |

## 3. 재사용·통합 개선

배포 facts와 adapter 판정을 한 모듈로 모았다. preflight와 serve가 하나의 지원 표를 공유한다. Rust 툴체인은 스크립트 하나가 모든 workflow에 공급한다. 새 시험은 verify.sh 또는 RC 필수 workflow에 편입했다(T1 탐침 4개, large_backfill, mid_ddl_interruption, adapter_differential, pyright 필수).

## 4. 기능별 검증 결과

| 축 | 결과 |
| --- | --- |
| 계약·타입 | 지문 golden 불변, 값 대조 불일치 0, 언어 호환 골든 통과. 한계: TS create의 Time·Url이 `never` |
| 권한 | 실행 경로 10×시나리오 4, 재현된 우회 없음. Linux run 52065010763 success |
| 조합 | 공식 CLI·설치 SDK·관리형 worker로 업무 흐름 다섯 개(job→전이→이벤트, 외부 효과→반영→복구, 파일→job→권한, 승인→재시작→재개, outbox→전달→중복 방지) |
| 어댑터 | PG/MySQL differential 요청 46개. MySQL 8.4 live 시험 통과 |
| 이행 | CLI+PG17 이행 시나리오 5개. Int·Decimal 범위 축소는 기존 행을 소급 검사하지 않는다(preflight `--live`가 Int만 경고) |
| 운영 안정성 | 같은 SHA의 PostgreSQL long soak 190분 PASS. fault 37개, 294,118 시도 중 예기치 않은 코드 0, 장애 창 밖 실패 0, 창 안 실패 0.62%. read p99 39ms, write p99 107ms. job 22,933개 전부 성공, 중복 0. RSS +292KiB. MySQL은 직전 run(b674298f)에서 PASS |
| 플랫폼 | Linux x64·arm64, macOS arm64·Intel(CI). Docker는 x64 CI 이미지와 로컬 arm64 |

## 5. 독립 검증

공개 문서만 읽는 새 구현자가 처음 보는 요구사항 두 세트를 구현했다. 수용 시험은 저장소 밖에 숨겼다.

| | 세트 1 FacilityOps | 세트 2 LabSample |
| --- | --- | --- |
| 1단계 | 29/30 → 재실행 30/30, 38.7분 | 34/36, 30.4분 |
| 2단계 변경 | 42/42(3 skip), 6.1분, 새 우회 없음 | 42/46(1 skip), 6.7분, 새 우회 없음 |
| 실패 원인 | 간헐 1건(구현자 코드) | 구현자 오류 1, 키트 모호성 2. AIP 결함 0 |

업무 규칙·권한·동시성·상태 전이·변경 대응은 두 도메인 모두 공식 경로로 구현됐다. 반면 HTTP 계약 표면은 두 세트 모두 게이트웨이가 필요했다. 맞춤 REST 경로, 다중 인증, 동기 웹훅 응답, 업무 규격 외부 발송, 시험 초기화가 그렇다. 그래서 이 부분은 AIP 단독 성공으로 세지 않는다.

## 6. 남은 결함과 blocker

- **blocker(출시)**: 소유자 승인. 정식 패키지 이름. 첫 Release에서만 확인되는 아카이브 다운로드·attestation·`release.yml#build-cli`(glibc 2.34 상한, 컨테이너 안 1.101.0 설치). 교차 공급자 독립 검증.
- **알려진 한계**:
  - `expose create internal` 없음
  - 1초 미만 재시도와 지정 멱등 키 없음
  - 확장 호출마다 worker를 새로 띄운다(Node 약 100ms)
  - 정리 훑기 인덱스 없음(행 수백만 이후)
  - 기존 MySQL 배포는 `adopt-external --apply`를 다시 실행해야 owner 인덱스가 생긴다
  - Intel macOS worker sandbox 미확인
  - 수정 뒤 MySQL soak는 다시 돌리지 않았다
- **원인 미확인**: `http_blackbox` 연결 실패 1회. macOS 1회 실패는 runner 미배정 취소였다.

## 7. 1.0 지원 범위 제안

[matrix/support-proposal.md](matrix/support-proposal.md)와 `product/SUPPORT.md`(지원 11, 조건부 8, 제외 0)를 따른다.

| 단계 | 범위 |
| --- | --- |
| 지원 | 정의 검사, 스키마·타입, 선언형 읽기와 표준 쓰기, 계약 HTTP, 생성 binding, JWT·principal, 서버 검증, 트랜잭션. PostgreSQL 17 |
| 조건부(옵트인) | 관리형 job과 effect journal, PostgreSQL RLS tenancy, 암호화(PostgreSQL 제공 경로), Python worker(3.11+), 확장 ABI stable 표면 |
| 실험 | MySQL 8.4 기능 빌드, 브로커·객체 저장소 일부, `ctx.actor` |
| 외부 게이트웨이 조합 | 맞춤 REST 경로, 다중 인증, 동기 웹훅 응답, 업무 규격 외부 발송. `product/OPERATIONS.md` "AIP 앞에 게이트웨이를 두는 경우" |

## 8. SHA와 CI 상태

- 최신 main: `0fa95530`(RC 뒤 문서만)
- RC: `7262182b`. `release-candidate.yml` run 52109405033 시도 3 success(37 job, 36 success, 이름으로 허용한 skip 1). 시도 1·2는 macOS hosted runner 미배정으로 취소
- 같은 SHA의 long soak(PostgreSQL) 52109438384 PASS
- 로컬 release gate `beef74ba` ALL STEPS PASSED

## 9. 출시 전 남은 일

1. 소유자 승인과 정식 패키지 이름 확정
2. `release.yml`로 첫 Release 빌드(glibc 상한, 아카이브, attestation 확인)
3. 교차 공급자 독립 검증
4. 선택: 수정 뒤 MySQL long soak 재실행, `expose create internal` 설계 문서, 정리 훑기 인덱스
