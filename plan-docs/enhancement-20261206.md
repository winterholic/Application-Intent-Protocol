# AIP 후속 고도화 실행 계획 (2026-12-06)

기준 main: `57f04b31823642b9c98bdc2043d448ab3b00a603`. 사용자 지시: 코드 개선 우선, 대규모 검증 후순위, 독립 단위별 main 반영. 출시/태그/패키지 게시/운영 DB 변경 금지. 제품 경로 `aip service` 우선; PoC 성과와 구분한다. 기존 [원칙](../docs/PRINCIPLES.md), [1차 안정화](stabilization-20261206-package1.md), [교차 감사](stabilization-20261206-cross-review3.md)를 유지한다.

## 작업 순서 및 완료 조건

| ID | 범위 | 구현 목표 / 경계 | 상태 |
|---|---|---|---|
| CORE-01/02 | sema, identity, SQL/SDK facts | 공유 PK chain 해석 및 cycle/invalid target 처리, 소비 경로 대조. 기존 digest/외부 채택 영향 분리 | 부분 반영 |
| CORE-03/04 | SQL generation, migrate/adopt | identifier namespace와 기존 schema 비교/upgrade 경로의 잔여 결함을 좁게 수정; 자동 데이터 삭제 금지 | 부분 반영 |
| CORE-05/07 | scalar, arithmetic, time | compiler/runtime/SDK 범위 불일치 수정; 새로운 int64 wire 의미는 별도 결정 | 부분 반영 |
| CORE-08 | CLI/service compiler | check/gen/init/migrate/serve의 공유 검증 경계 대조; target-specific 검증을 무조건 강제하지 않음 | 부분 반영 |
| SEC-11/13 | reference, worker grants | caller-supplied refs와 delegated refs 구분, 기존 access 경계의 누락 수정; 의미 변경 별도 결정 | 부분 반영 |
| SEC-12/14/15 | policy, auth, diagnostics | tenant 관계 경로 및 재인가/오류 노출 검사; actor/tenant 의미 무단 변경 금지 | 부분 반영 |
| RUN-09/12/13 | transport, job, pool | committed outcome 보존, deadline 및 취소/정리 경계 일치; 동기/비동기 tx 경계 유지 | 부분 반영 |
| RUN-10/11 | durable effect/job | pending/unknown 복구 가능성 개선; 외부 mutation 자동 재실행 금지 | 부분 반영 |
| SDK-01/03 | TS/Python clients | 응답 검증 및 상태 분류 차이를 대조, 기존 유효 호출 유지 | 부분 반영 |
| DX-07/09/11 | capabilities, diagnostics, explain | 기존 카탈로그와 분석 기능 재사용, 정보 공개 범위 변경은 분리 | 부분 반영 |

## 작업 방식
- 각 묶음 착수 시 최신 main 및 관련 실제 코드 확인, 중복 변경 제외. 작은 의미 보존 변경과 회귀 소스를 우선한다. 같은 핵심 파일의 충돌을 피한다.
- 작업 단위별 커밋/기록. 기존 정의의 공개 의미, wire, digest, DB schema 변경이 필요한 경우 영향과 대안 기록 후 승인 범위 분리. 새 문법은 다섯 작성 형식 고려.
- 전체 Rust/PG/SDK/릴리스 검증은 후순위. 가능한 경량 정적 확인만 실행하고, 추가한 회귀를 통과로 기록하지 않는다. CI 대기로 독립 작업을 중단하지 않는다.
- 완료 기준: 코드 변경, 회귀 소스, 변경 범위/한계, 검증 상태를 구분. 미구현 작업은 명시한다.

## 진행 기록
- 계획 수립. 이후 커밋 및 미검증 항목을 아래에 누적한다.

### 1차 코드 반영
- `3a484ca4` CORE-01/02: sema에서 공유 PK의 실제 identity kind를 root까지 순회. 직접 FK 대상은 유지하며 숫자/UUID 연쇄 테스트 추가. rootless cycle은 기존 숫자 fallback을 유지(유효성 변경 미결정). 기존에 잘못된 UUID facts/digest와 배포 schema의 자동 이관은 하지 않음. SQL `id_kind`는 이미 facts를 읽으므로 별도 런타임 추론을 추가하지 않았다. 전체 소비 경로 및 external adoption 검토는 남음.
- `3bf2caff`, `fe13925d` SDK-01/03: Python bundle/compose 응답이 요청 연산의 수/순서/생성 resource 및 ops span과 일치하는지 검사. 잘못된 성공 및 boolean ok가 없는 오류를 미확정으로 유지. 기존 no-compose legacy 응답 허용. 회귀 추가. identity 값 종류 전체 검증은 별도.
- `973ec169`, `65f38613` SDK-01/03/RUN-09: 이전 apply 호출에서 남은 pending key의 첫 재시도도 실행 전 거절을 확정 실패로 처리하지 않도록 TS와 정합화. 명시 key 없이 동일 요청을 복구하는 회귀 추가. 메타데이터 recovered도 이전 호출 복구를 표시.
- 확인: 원격 ref 반영 성공. Rust/Python 전체 빌드와 DB/SDK 테스트 미실행. 새 회귀는 작성만 했음.

### 2차 코드 반영 및 다음 작업 경계
- `4d0a9781` RUN-09/12: 쓰기 확장 COMMIT 전 SQLSTATE 57014를 WIRE.DEADLINE_EXCEEDED로 분류. 직접 쓰기와 일치하도록 기존 분류 보완. 순수 분류 회귀 작성, 미실행.
- `ede238ff` CORE-03/04/08: 컴파일러가 요구하는 Ref 대상의 명시적 id 조건을 migration의 facts 구조 검증에서도 강제. 기존 정당한 id 없는 관계 테이블 자체는 허용. 잘못된 facts의 DDL 생성 전 거부 회귀 작성. 자동 생성 인덱스/sequence/외부 매핑 전수 검토는 남음.
- `34c8b9dd`, `7bdd0d2e` SDK-01/03: Python 직접 apply, extension, bundle/compose 성공 응답의 필수 결과 구조와 tags/boolean 메타데이터 검사 통합. malformed success는 키를 유지. TS/Python의 모든 ID 값·wire 검증을 일치시킨 것은 아님. mock 회귀 작성.
- `0e98e8ab` RUN-09: 직접 쓰기의 멱등 advisory lock 도중 연결을 잃으면 기존 공통 COMMIT 전 DB_UNAVAILABLE 분류 사용. PG fault-injection 추가 검증 필요.
- `347f986c` RUN-10/11: 외부 HTTP 결과 UNKNOWN 기록에도 공통 commit_effect 적용. journal COMMIT 응답 유실을 일반 DB 오류로 덮지 않음. 기존 외부 mutation 재실행 정책은 변경하지 않음. 해당 장애 주입 회귀는 후속.

### 분리해 둔 후속 조사/결정
- CORE-01/02: 공유 PK rootless cycle을 계속 허용할지, 과거 잘못 생성된 UUID chain의 facts/DB marker 및 adoption 이관을 어떻게 처리할지. CORE-05/07: 기존 arith의 transition/effect 범위 계약과 scalar Time UTC/leap second 경계는 비교 자료를 확보하고 의미 변경 없이 확인할 반례부터 찾는다. 이번 묶음에서 추가 구현하지 않았다.
- SEC-11/13: `ensure_refs_readable`은 literal 참조를 검사하고 compose의 Item은 서버 정의 경로에서 값 복사. 기존 위임 참조 의미, read extension 무선언 접근 및 write extension grant object의 형태를 바꾸는 결정은 분리. SEC-12/14/15: durable dispatch가 root/child 인가 후 read에서 tx를 종료하고 data_read를 수행하는 경계를 확인. 단순 선검사 추가를 권한 원자성 보장으로 기록하지 않음; 정책 변경과 read snapshot/lease 경계를 함께 설계할 필요. 보안 트랙 코드 변경 없음.
- RUN-09/12/13: worker와 SQL의 남은 deadline 및 pool/취소 경계, RUN-10/11: nested job pending 재개 및 provider 확인/대사. 외부 재실행은 provider의 안전성 근거 없이 확대 금지.
- DX-07/09/11: 현재 /capabilities는 operation_descriptors 및 infrastructure catalog를 사용. resource/read/apply 카탈로그 추가는 호출자 공개 범위, 내부 transition 제외, metadata 가시성, fingerprint와 함께 결정. CLI의 기존 생성 계약·진단과 중복하지 않도록 검토. 이번 묶음에서 DX 코드 변경 없음.
- SDK-01/03: Python의 결과 ID 검증은 현행 wire와 생성 binding 경계를 정리한 뒤 보완. 이번 범위는 응답 구조 및 pending 수명.

검증 상태: 코드와 회귀 소스 main 반영; 전체 Rust/Python/TS 빌드, fmt/clippy, PostgreSQL 실측 및 신규 회귀 실행 미실시. 운영 DB/출시/태그/패키지 게시 없음. 나머지 항목을 완료로 표시하지 않는다.

### 3차 코드 반영 (기준 8f6ce204)
- `7ad5b923`, `2b523e82` CORE-05/07: compiler sema의 Date/Email/Decimal 검증 구현을 V2 runtime scalar binding에서도 재사용. 기존 양쪽 구현이 동일함을 소스 대조. runtime의 public valid_email 경로 유지. 잘못된 Decimal precision/scale의 underflow 방지. 윤년, 날짜 경계, 소수 정밀도, 이메일 회귀 소스 추가. Time의 RFC3339 처리나 산술 연산 계약 자체는 변경하지 않음.
- `cbd4a8b8` SEC-12/14/15: durable job read/aggregate 결과 반환 전 배포 fence, 인증 grant, lease, nested authorization chain, implementation digest를 재확인. 장시간 read 중 heartbeat를 막지 않도록 별도 read transaction 유지. 조회와 정책 평가가 단일 snapshot이라는 보장은 아니며, 동일 snapshot/lock 의미와 동시성 비용은 별도 설계. 성공 조회 후 pool release 실패로 결과를 덮지 않음. 권한 변경/lease 상실/배포 변경을 read 중 유도하는 PG 회귀는 후속.
- 남은 부분: transition/effect arithmetic 경계, Time/SDK 정합성, 참조·확장 access 정책, durable snapshot/취소/복구 및 DX. 이번 변경은 해당 묶음 전체 완료가 아님.
- 검증: 소스 비교 및 main 반영 확인. Rust 빌드, fmt/clippy, PostgreSQL 및 추가 회귀 실행 미실시. 공개 wire/DSL 변경, 출시/태그/패키지 게시/운영 DB 작업 없음.

### 4차 코드 반영 (기준 c1a73f46)
- `3fac2215` SEC-11/13: read extension의 Mongo/Redis grant를 WorkerHost dispatch 전에 검사. 정확한 collection 및 Redis exact/prefix 규칙 재사용. adapter 자체 검사 유지. 순수 grant 판정 회귀 추가; 실제 custom host 호출 회귀는 미실행/후속.
- `82b1d37a` SEC-13/14, RUN-10: 중첩 Job의 worker 입력 타입·범위, 정확한 {input,key}, 깊이, child grant subset을 journal claim 및 replay 전 검사. 기존 authorization planner만으로 부족한 JS-safe Int 등 worker 검사를 앞당김. Node/Python worker의 jobs.run payload 대조. 순수 회귀 작성.
- `d663536e`, `1c18c9bb` RUN-10/11: effect none + 빈 access의 중첩 작업에서 worker 기동/실행 실패 시 lease·인가 확인 후 PENDING intent 제거를 정확히 1행 및 COMMIT 확인한 경우에만 허용. 일반 managed child의 기동 실패는 기존 pending 유지, 실행 결과 journal 정책 변경 없음. 이미 확정된 결과/unknown 외부 mutation 재실행 금지. 삭제 후 같은 key의 입력을 다시 묶을 수 있는 기존 known-not-sent 패턴 사용(순수 작업에 한정). helper 회귀 작성; 실제 PG crash/retry 경로 미검증.
- `7e1c06e3`, `c0e73b3e` SEC-14/15, RUN-09/10: trusted job host의 인증 상실/배포 및 구현 변경/worker 실패를 invocation 종료 조건에 포함하여 worker catch로 성공 전환하지 못하게 함. 일반 업무 거절은 기존처럼 catch 가능. 분류 회귀 추가.
- 남은 작업: literal/delegated Ref 정책, typed write grant 및 read extension 무선언 접근 계약, managed nested retry/unknown journal 및 deadline/cancel/pool 경계, DX-07/09/11. 이번에 DX 코드 작업하지 않음. 전체 Rust/PG/SDK 검증 및 fmt/clippy 미실행. 출시/태그/패키지 게시/운영 DB 변경 없음.

### 5차 코드 반영 (기준 77e71b0f)
- `92552093` DX-07/09/11: 제품 `aip service catalog/diff/explain-read`를 로컬 작성자 도구로 추가. 다섯 정의 형식의 기존 load 경로, SDK full-binding fingerprint, operation_descriptors 및 PostgreSQL read/aggregate planner를 재사용. catalog는 internal 전이/extension 제외, 노출 read/aggregate/apply/create/compose 및 operation 목록 제공. diff는 실행 digest와 SDK fingerprint 변경 구분 및 이름별 추가/삭제/변경 출력. explain-read는 고정 now 및 선택적 가상 actor, 비용 추정·기한·dependency·결과 타입·parameterCount 출력, SQL은 명시적으로 요청할 때만 출력하고 바인딩 값은 제외. DB 연결·실행·인가·배포 검증 없음. 단위 회귀 소스 3개 추가. HTTP /capabilities나 wire/DSL/fingerprint 산출 방식은 변경하지 않음.
- `a5862d35` 시작 가이드에 사용 예시 및 검증 범위/한계 명시. 기존 출시 가이드 실행 검증과 구분.
- 10개 묶음 모두 부분 반영 단계에 도달했으나 완료로 표시하지 않는다. 남은 DX: public catalog 범위 결정, resource 상세 변경 원인 및 호환성/DDL 위험 평가, write/compose 실행 설명. 다음 구현은 기존 CORE/SEC/RUN 잔여 항목과 함께 우선순위를 다시 확인한다.
- 검증: source 대조 및 원격 main 반영 확인; CLI 실제 실행, Rust 빌드/fmt/clippy, PostgreSQL 및 회귀 테스트 미실행. 출시/태그/패키지 게시/운영 DB 변경 없음.

### 6차 잔여 결함 개선 (기준 4f1a261c)
- `c5571c58` CORE-03/04/08: migrate 구조 검증을 compiler field 규칙과 일치시킴. 다중 nullable suffix, nullable/잘못된 대상의 id, 자기 참조 공유 PK, Text/Int 이외 range, 음수 Text 길이 거절. 명시 id가 없는 관계 테이블 허용 유지. 이전 shared UUID chain의 DDL/metadata 이행은 별도이며 자동 변경 없음. 구조 검사 회귀 추가.
- `bcec0cd4`, `b8f80497` SDK-01/03: Python apply success의 비문자 code가 set membership TypeError로 복구를 중단하지 않도록 미확정 key 유지. operation descriptor가 객체가 아니거나 Enum values가 배열이 아닐 때 typed protocol error, Decimal precision/scale의 canonical bounded 표기 검사, 과도한 protocol version 정수 변환 예외 처리. 비정상 응답 후 같은 key 복구 및 descriptor 회귀 작성. 유효 공개 wire 변경 없음.
- `597885a1` CORE-05: 기존 PostgreSQL Int 범위의 runtime enforcement가 arithmetic assignment만 검사하던 누락을 수정. transition의 일반 대입, update effect의 일반 대입, create effect의 명시 대입도 동일 transaction의 RETURNING 결과로 검사. nullable Int에는 NULL 허용, non-null에는 NULL 거절. 기존 DDL/fingerprint 유지, 범위 위반 BAD_VALUE 및 전체 rollback 정책 유지. SQL predicate 단위 회귀 추가. PostgreSQL 실제 rollback/효과 조합/외부 schema 회귀는 후속. DB default나 명시되지 않은 필드 및 다른 adapter의 범위 검증은 이번 범위 아님.
- 검증: 원격 소스와 compiler/runtime 분기 대조 및 커밋 확인. Rust/Python 실제 실행, PG 회귀, fmt/clippy 미실시. 신규 SQL/권한 oracle 가능성 포함 후속 통합 검증 필요. 출시/태그/패키지 게시/운영 DB 작업 없음. 기존 10묶음 상태는 부분 반영 유지.

### 7차 실행 기한·자원 회수 개선 (기준 c547c8bc)
- `255ffe14` RUN-09/12/13: transport의 절대 expires를 PostgreSQL write worker 준비 경로에 전달할 수 있는 prepare_write_in_until 추가. 기존 호출 API 유지. worker 기동 이후 새 전체 deadline을 부여하지 않고 더 짧은 기한 사용. ctx apply/create/read 및 최종 checks 전 남은 예산 기준 statement_timeout 갱신, read 자체 budget도 상한으로 적용. 1ms 미만은 timeout=0(무제한)이 되지 않도록 거절. DB 연결 실패 분류 유지. 순수 budget 회귀 소스 추가.
- `e95c6318` RUN-09/12: HTTP write extension의 idempotency claim transaction 재시도마다 남은 statement_timeout을 계산하고 동일 expires를 worker와 journal update 및 COMMIT까지 전달. COMMIT 전 timeout과 COMMIT 결과 불명 경계 유지. SQL별 timeout은 단계 시작 시점에 산정하며 전체 요청 absolute timeout이 별도로 적용된다. 서버 측 query cancellation 즉시 보장 또는 모든 내부 SQL에 개별 재산정을 적용한 것은 아니다.
- `06f85607` RUN-13: worker stdin 전송 오류에도 부분 frame 가능성이 있으므로 protocol 폐기·token 제거·process tree 및 cgroup 종료. Worker Drop에서 명시적으로 kill_all 재사용하여 비동기 stop 취소 경계 보강. 기존 cgroup guard cleanup 유지.
- SEC-11: ensure_refs_readable의 literal Ref 검사 및 UUID actor 매핑 경로 확인. 서버가 복사하는 compose Src::Item에 동일 정책을 적용하면 기존 위임 계약 변경이므로 이번에는 건드리지 않음.
- 남은 범위: 직접 apply/다른 adapter 및 durable job의 절대 deadline, pool/query cancel fault injection, worker stop 취소/프로세스 재사용 시험, shared identity migration 및 SDK Time. 이번 작업은 전체 RUN 완료가 아님.
- 검증: 원격 소스 대조 및 main 반영 확인; Rust build/fmt/clippy, PostgreSQL timeout 및 worker process fault injection, 회귀 실행 미실시. 출시/태그/패키지 게시/운영 DB 변경 없음.

### 8차 직접 쓰기 및 durable lease 실행 예산 (기준 ddbf0973)
- `33796ac1` RUN-09/12/13: V3 owned apply/bundle/compose의 전체 시작 시각 기준 remaining_write_ms 및 refresh_write_timeout 공통화. 각 재시도와 최종 검사/COMMIT에 남은 SQL 예산 적용, 1ms 미만 거절, absolute timeout 사용. 서버가 COMMIT을 명시적으로 거절한 경우 commit_sent를 내리므로 후속 재시도 중 pre-COMMIT timeout을 결과 불명으로 오분류하지 않음. 미확정 COMMIT은 기존 정책 유지. 순수 budget 회귀 추가.
- `cd3f7f6d` RUN-09/12: 직접 HTTP /apply(atomic 및 compose 포함)의 멱등 잠금/조회/선점, 업무 SQL, 최종 검사, 결과 기록, COMMIT 단계에 동일한 시작 시각의 남은 statement_timeout 적용. 기존 2초 총 기한 및 재시도 정책 유지. 각 단계의 추가 SET LOCAL 왕복 비용과 실DB 취소/rollback은 측정하지 않음.
- `f52badd9` RUN-09/12: durable locked_lease에서 실제 행 잠금 획득 후 DB clock 기준 lease/attempt/run deadline 중 최소 잔여시간으로 statement_timeout과 lock_timeout 제한. relational effect COMMIT 및 HTTP/nested job PENDING intent COMMIT 직전 재확인. 기존 5초 SQL/2초 lock 상한을 확대하지 않으며 0ms 무제한 방지. 순수 budget 회귀 추가. worker invoke 및 외부 전송 자체의 절대기한 통합, 긴 SQL 중 취소/heartbeat, 이미 보낸 외부 효과의 결과 기록 복구는 후속 작업. COMMIT ACK 불명 처리 변경 없음.
- CORE-01/02: 기존 migration은 idKind 변경 시 별도 identity/FK 재매핑이 필요하다는 Unsupported 판정을 이미 내림. 과거 UUID chain metadata/실DB 구조에 대한 증거 없는 자동 변경은 하지 않음. 실제 역사적 배포 확인 및 안전한 metadata-only repair 판정은 별도.
- 검증: 원격 소스 및 main 반영 확인; Rust build/fmt/clippy, PostgreSQL 실행·경쟁·timeout 및 회귀 테스트 미실시. 출시/태그/패키지 게시/운영 DB 변경 없음. 기존 10묶음 전체 완료로 표시하지 않는다.

### 9차 중첩 Job 복구 및 공유 identity 검증 (기준 c81d54dd)
- `8b4ca676` RUN-10/11: effect none + 빈 access인 nested worker 실패에서 PENDING 삭제 대신 FAILED의 명시적인 retryablePure marker를 기록. request_digest 및 effect_key 유지, 동일 입력을 재검증하고 같은 row를 PENDING으로 되돌린 뒤 재실행. 기존 일반 FAILED 결과 및 managed child는 재시도 대상으로 확대하지 않음. 기존 상태와 nullable result 컬럼을 사용하므로 DDL 변경 없음. 순수 marker 회귀 추가. 파일 조회 성공 후 pool release 오류로 결과를 덮지 않음. 이전에 삭제된 row는 복구 불가. HTTP known-not-sent 처리 및 실패 기록 전체는 이번 변경 범위 아님.
- `5adedac6` SEC-14/15, RUN-10/11: nested error/replay에서 trusted host의 UNAUTHENTICATED, DEPLOYMENT_CHANGED, IMPLEMENTATION_CHANGED, WORKER_FAILED를 STEP_FAILED로 변환하지 않음. 기존 fatal_job_host_error에 전달되어 worker catch로 성공 전환하지 않도록 함. nested 결과 저장 전 bundle digest 재확인, PENDING row 정확히 하나를 업데이트한 경우만 commit. 분류 회귀 보완. managed retry 확대나 외부 전송 재시도 계약 변경 없음.
- `80fd94b3` CORE-01/02/03: 신규 init/plan/apply/preflight facts에서 shared id와 즉시 참조 대상의 실제 id_kind 일치 검사. UUID chain 중간/말단 누락 및 numeric chain 오기입 거절. historical DDL 재생성용 creation 경로는 유지하여 이전 marker 확인 가능. 기존 배포 자동 metadata 수정/데이터 변환 없음. 기존 idKind 변경 Unsupported 유지. 순수 회귀 추가. 과거 rootless 공유 순환 정책은 변경하지 않음.
- 검증: 원격 소스 및 DDL 상태 CHECK/nullable result 확인, main 반영 확인. Rust build/fmt/clippy, PG journal reopen/mismatch/COMMIT fault injection, UUID historical migration 회귀 실행 미실시. 출시/태그/패키지 게시/운영 DB 변경 없음. 전체 10묶음은 부분 반영 유지.

### 10차 HTTP 효과 복구 및 SDK scalar 경계 (기준 a6f96511)
- `8beddb29`, `cbb26606` RUN-10/11: HTTP known-not-sent/safely-resendable 오류에서 PENDING 삭제 대신 기존 digest를 보존하는 FAILED retryableHttp marker 기록. 동일 digest 검증 이후만 안전한 실패를 PENDING으로 재개. 일반 HTTP의 unresolved intent는 계속 차단, webhook은 기존 stable webhook-id 계약을 유지. 이전에 결과가 불명확한 webhook 재전송 실패를 최초 전송 실패의 증거로 간주하지 않고 unresolved intent 유지. 결과 확정 UPDATE의 상태/영향 행 수 검사. 기존 DDL 및 retryLater 호출 계약 유지. marker 단위 회귀 추가. 과거 삭제된 digest 복원 불가, receiver dedupe 실측/전송 fault injection 및 DB ACK 복구 미실시.
- `b52c84eb`, `b568b274`, `67c1e09d` SDK-01/03, CORE-07: Python Json operation output에 null/배열/객체/유한 scalar 허용, NaN/Infinity/비JSON 값/순환 거절. malformed principal/idWire의 Python 내부 예외 경계 보완. TS scalar descriptor의 누락 type/비객체 및 배열 record 거절. Time은 source 비교상 worker/TS/Python의 네 자리 AD RFC3339 도메인이 이미 일치하므로 계약 확대하지 않고 Python 회귀 추가; PostgreSQL read normalization의 10000년/1 BC 예외는 read output에 한정. Python JSON/Time/session 회귀 추가.
- 검증: 원격 소스와 기존 DDL/타입 도메인 대조, 커밋 확인. Rust/Python/TS 빌드 및 회귀 실행, 실제 HTTP/PG fault injection 미실시. 전체 10묶음 부분 반영 유지. 출시/태그/패키지 게시/운영 DB 변경 없음.

### 11차 교차 감사: managed IPC, effect 기록, 변경 분석 (기준 60083b36)
- `ba9b89b8` SEC-13/15, RUN-10: 공식 Node/Python worker의 call frame 6개 키, 양의 safe-number call ID, nonempty token/op/name 검사를 managed dispatch 전에 적용. 임의 actor/추가 필드, 누락 input 및 잘못된 ID 거절. trusted IDEMPOTENCY_MISMATCH를 fatal host error로 전달하여 catch 후 성공 처리하지 않도록 함. 공식 정상 frame 변경 없음; malformed custom frame의 기존 허용은 제거. 회귀 소스 추가.
- `18142b3e` DX-09: local service diff에 resourceDetails 추가. 기존 resource 이름 단위 변화에 더해 fields/aggregates/transitions/extensions/invariants/exposeApply 멤버의 추가·제거·변경과 identity/rowRead 변화 표시. 정책식/기본값 원문 출력 없음. migration/compatibility 판정은 하지 않음. 기존 report 필드 및 계약 지문 유지. 회귀 소스 추가.
- `94141af7` RUN-10/11, SEC-13: HTTP/Webhook managed effect의 정확한 input envelope 및 key/url 타입을 journal claim 전에 확인. 공식 worker frame과 일치하며 payload Json 도메인은 유지. relational failure 기록 INSERT 충돌의 affected rows=0을 확정 거절로 반환하지 않고 EFFECT_UNKNOWN으로 보수적으로 처리. HTTP input 회귀 추가.
- 교차 감사: explain-read scalar::parse 및 planner signature, Plan/Caller 구조, fixture 경로/read request 형태, CapabilityPrincipal permits/Default, nested exact helper 및 실제 aip_effects DDL 확인. 공유 PK 및 bounded Int 검사 회귀 소스 대조. 직접 참조는 기존 rowRead 검사를 하고, compose server-copied Src::Item 및 참조 대상 lock 전략 변경은 위임/동시성 계약 결정이 필요해 보류. 전체 저장소 감사 완료는 아님.
- 검증: 위 소스 대조 및 커밋 확인. Rust/TS/Python 컴파일·테스트·PG 실행 미실시. custom IPC 실패 및 새로운 journal race 실측 필요. 출시/태그/패키지 게시/운영 DB 변경 없음. 기존 10묶음 부분 반영 유지.

### 12차 Decimal 타입 공통화 및 nested launch 복구 (기준 2ba6458f)
- `4a615795`, `c021d835`, `b9cc2690` CORE-03/05/07: runtime scalar, SQL 생성, migration에 각각 존재하던 동일 normalized Decimal descriptor parser를 spike-v2-read::scalar::decimal_type으로 공통화. 기존 precision 1..38, scale 0..precision, 정규화된 ASCII 십진 표기 규칙 및 nullable 처리 위치 유지. 정상 DDL 및 wire 계약 변경 의도 없음. 경계/비정규 descriptor 회귀 소스 추가. DSL 원문 parser와 compiler literal validation 자체는 변경하지 않음.
- `351f964f` RUN-10/11: 신규 또는 안전하게 재개한 managed nested job에서 worker launch가 실패하여 invocation이 시작되지 않은 경우 기존 request_digest 보존한 FAILED retryableBeforeInvoke marker로 전환. 동일 입력의 재시도 허용. 이전 unresolved intent가 있는 managed child는 후속 launch 실패만으로 기존 실행 불확실성을 해소하지 않음. 기존 pure marker 유지, 일반 managed 실행 도중 실패와 불확실한 효과의 자동 재시도 범위 확대 없음. marker 회귀 보완. DB DDL 변경 없음.
- 검증: 원격 소스/동일 parser 규칙 및 worker launch/invoke 분리 경로 대조, main 반영 확인. Rust build/fmt/clippy, 회귀 실행, PostgreSQL journal recovery 및 worker startup fault injection 미실시. 기존 10묶음 부분 반영 유지. 출시/태그/패키지 게시/운영 DB 변경 없음.

### 13차 durable retry 관측 정합성 (기준 821850f7)
- RUN-09/10, DX-11: PostgreSQL job retry UPDATE가 실제 상태를 RETURNING하도록 별도 retry_after_state를 추가하고 기존 bool API는 유지. 최종 시도에서 FAILED가 저장되면 메트릭/OTLP도 FAILED로 분류. settlement COMMIT ACK 복구 역시 실제 예상 상태를 대조하며, 기동/재인가 실패는 기록 성공 이후에만 관측한다. lease CAS, 재시도 횟수/기한, 외부 effect 재전송 정책 및 wire/DDL은 변경하지 않음.
- 회귀 소스: 마지막 attempt FAILED, stale lease None, 다음 claim 불가, 재시도 가능 QUEUED 검증. 실행·fmt/clippy는 CI 전 미검증. 출시/태그/패키지 게시/운영 DB 변경 없음.

### 14차 heartbeat 장애 기한 및 CI 복구 (기준 52f44283)
- RUN-09/12/13: heartbeat의 interval wait, pool acquire, DB guard/heartbeat/COMMIT 및 pool reset을 마지막 성공 heartbeat 기준 12초의 절대 기한으로 제한. 응답 없는 DB future가 허용 시간을 무한히 늘리지 않도록 함. timeout은 기존 DB_UNAVAILABLE 경로 사용; 기존 짧은 장애 허용, lease CAS, journal 불확실성/자동 재실행 정책은 유지. timeout 시 pool의 미반납 연결은 기존 Drop 경로로 폐기. 실제 네트워크 단절 및 짧은 장애 PG 시험 미실행. 순수 async regression 추가.
- CI: 52f44283의 service/SDK/storage/Verify 로그가 지적한 동일 durable.rs rustfmt diff 교정. 새 코드의 전체 fmt/clippy/compile 및 DB 검증은 아직 미실행. 출시/태그/패키지 게시/운영 DB 변경 없음.

### 15차 PostgreSQL 장애 주입 및 settlement 소유권 경계 (기준 83884821)
- exact SHA CI 14/16 success; Verify head-fast success, core failure, Release Gate failure. Core의 durable_job_commit_loss 2/3: ACK 유실/COMMIT 미도달 통과, COMMIT 전 단절은 SUCCEEDED이나 attempt=3(기대 2). epoch=2의 attempt/lease 만료 로그 확인. 장애 원인 중 test TCP proxy의 작은 분할 write와 Nagle/delayed ACK 지연 가능성을 발견하여 양쪽 socket TCP_NODELAY 적용. 원인 확정은 동일 fault test 재실행 후 판단; fixture 10초 deadline, 기대 attempt=2, journal 검증, 실제 제품 재시도 정책은 변경하지 않음.
- RUN-09/12: settlement의 최초 잠금에 owner fence 추가. lease 소유권이 없어졌으면 기존 exact ACK reconciliation 먼저 수행하고 불일치 시 종료. 명시적인 LEASE_LOST도 후속 settlement 반복/실패 기록 없이 종료. 소유권 상실을 성공/실패로 확정하지 않음. 기존 claim recovery/lease 만료/COMMIT uncertainty 정책 유지.
- 검증: 83884821 이전 fmt 및 Service/SDK/Storage 복구 확인. 이번 변경의 컴파일, fmt, fault proxy 실측 및 PG 회귀는 미실행. 운영 DB/출시/태그/패키지 게시 없음.

### 16차 Job 출력 저장 한도 분류 (기준 11fd4c83)
- RUN-09/10, CORE-08: PG 및 MySQL durable store에 finish_or_fail_oversized 추가. 기존 finish의 1MiB serialized JSON 검사와 bool API는 유지하며 PayloadTooLarge만 동일 lease CAS의 FAILED/WIRE.OUTPUT_TOO_LARGE로 정착시킴. DB 오류는 그대로 전달. PG settlement는 실제 terminal state/code 및 ACK reconciliation expected output을 일치시킴. MySQL 제품 경로도 새 메서드 사용. 자동 재실행을 피하되 수동 redrive 정책 및 journal/DDL 변경 없음.
- 양 DB 저장소에 큰 출력의 실패/attempt=1/출력 미저장/stale lease/다음 claim 없음 회귀 추가. PG 정상 완료 대조 포함. 기본 worker frame cap이 1MiB이므로 이 테스트는 저장 경계 직접 검증이며 IPC frame 초과 분류 자체는 변경하지 않음. MySQL 기존 attempt 진단 로그는 worker의 원래 결과 코드 기준이라 저장 실패 분류와 완전 일치하지 않을 수 있음.
- 직전 11fd4c83 CI는 관측 시점 4 success/12 in progress. 신규 컴파일, fmt/clippy 및 PG/MySQL 실제 회귀 미실행. 출시/태그/패키지 게시/운영 DB 변경 없음.

### 17차 MySQL read 재인가 및 settlement 오류 보존 (기준 a61933cc)
- SEC-12/14/15, RUN-09: MySQL durable read/aggregate 및 Mongo/Redis read가 별도 DB/adapter에서 완료된 후 admission을 재수행해 principal, root authorization, deployment/implementation, lease를 확인한 뒤 worker에 결과 전달. 외부 read는 최초 actor public ID도 대조. 같은 snapshot 보장이나 nested authorization chain 전체 구현은 아님. write/외부 재전송 정책 변경 없음.
- MySQL settlement 최초 row lock에 owner 및 유효 상태 확인 추가. 기존 lease의 확정 불가 상태에서 journal 조회/인가를 진행하지 않음. PENDING/UNKNOWN journal이 있어도 이미 관측한 COMMIT_UNKNOWN은 EFFECT_UNKNOWN으로 덮지 않도록 PG 경로와 일치시킴. stale settlement 및 실제 journal PENDING + COMMIT_UNKNOWN의 terminal state 회귀 소스 추가.
- CORE 검토: V4 Legacy extension의 18자리 초과 digit string 허용은 read_wire.rs에서 명시적으로 유지하는 기존 계약이므로 변경하지 않음. typed wire의 ID 제한을 Legacy에 소급하지 않음.
- 직전 a61933cc CI 관측 시점 2 success/14 in progress; 11fd4c83은 12 success/4 cancelled. 새 코드 fmt/clippy/컴파일, MySQL 실DB 및 조회 중 권한 변경 fault injection 미실행. 출시/태그/패키지 게시/운영 DB 변경 없음.

### 18차 MySQL nested authorization chain (기준 027b350d)
- SEC-13/14/15: MySQL JobHost에 root-to-leaf 실제 operation/input chain 보존. managed callback 전, 분리 read 반환 전, HTTP/native external 결과 기록 전, nested 결과 기록 전 모든 active operation 재인가. 조회 재인가에서 actor public ID 확인 유지. 이전의 root-only check 및 nested 완료 시 leaf-only check 제거. PG의 nested envelope/depth/typed input/grant subset 검사를 adapter용 wrapper로 공유해 journal claim/replay 이전에 동일 검증 적용. journal digest/DDL, 외부 효과 재실행 정책은 변경하지 않음. 동일 snapshot 보장이나 외부 효과 취소 보장은 아님.
- 기존 live MySQL regression에 잘못된 ancestor input으로 인한 leaf write 거절 및 부작용 없음, 올바른 ancestor chain의 정상 실행 확인 추가. PG shared helper의 기존 단위 회귀 유지. 실제 중간 권한 철회 경쟁 및 MariaDB 실행 미검증.
- 027b350d CI 12 success/4 failure; Service/SDK/Verify의 mysql_jobs.rs test formatting diff 교정. 별도 Linux runtime probe ownership diagnostic 실패도 확인했으나 이번 범위에서 수정하지 않음. 새 commit fmt/build/clippy/live DB 검증 미실행. RELEASE_BLOCKED 유지, 출시/태그/패키지 게시/운영 DB 변경 없음.

### 19차 MySQL HTTP journal digest 보존 및 취소 fault fixture 복구 (기준 277c1fc4)
- RUN-10/11: MySQL HTTP의 known-not-sent/안전 재전송 실패를 삭제 대신 기존 digest에 FAILED retryableHttp marker로 저장. 동일 요청만 FAILED -> PENDING 재개하며 ROW_COUNT=1 확인. webhook의 기존 불확실한 전송 후 후속 실패는 기존 unresolved intent 유지. query-only adapter의 기존 재시도 계약 유지. 일반 HTTP의 불확실한 전송은 계속 차단. native Mongo/Redis 삭제 경로와 nested 복구 및 과거 삭제된 digest 복원은 이번 범위 아님. DDL 변경 없음.
- 기존 live HTTP test에 실패 이후 동일 key의 변경 payload 거절 및 같은 query 재실행/결과 replay 검증 추가. 277c1fc4 CI 14 success/2 failure, Verify head-fast success. durable_job_commit_loss의 COMMIT 전 연결 단절 테스트 통과 확인. durable_cancel_settlement의 fault injector가 15차 owner fence 추가 전 SQL에 매칭되어 장애가 발동하지 않은 원인 확인, 실제 새 SQL에 맞게 needle 갱신. 별도 Linux runtime probe ownership 실패는 남음.
- 신규 fmt/build/clippy/실DB 및 webhook fault injection 미실행. RELEASE_BLOCKED 유지, 출시/태그/패키지 게시/운영 DB 변경 없음.

### 20차 MySQL native effect journal digest 및 불확실성 보존 (기준 9355107c)
- RUN-10/11: MySQL Redis/Mongo write의 known refusal은 기존 digest에 FAILED retryableNative marker로 저장하고 동일 요청만 FAILED -> PENDING 재개. ADAPTER_UNAVAILABLE은 실행 여부 미확정으로 UNKNOWN 보존. 기존 repeatable 판정에서 허용하는 동일 명령만 재시도하며 비반복 명령은 EFFECT_UNKNOWN으로 계속 차단. 이전 미확정 실행 뒤의 확정 거절도 기존 불확실성을 지우지 않음. DDL 및 PostgreSQL adapter 변경 없음.
- 기존 MySQL + recording stand-in 회귀에 refusal 이후 digest mismatch, 동일 요청 재거절, Redis/Mongo unavailable 이후 digest mismatch, 후속 거절에도 UNKNOWN 보존 및 정상 재시도 추가. 실제 Redis/Mongo 장애주입 및 신규 fmt/build/clippy/live MySQL은 미검증. 제품 수정 커밋 beacd7f1.
- 9355107c CI 14 success/2 in progress (Linux worker jobs 및 Linux cgroup v2 success, Verify head-fast success). Verify core 및 release gate 미완료이므로 기존 probe ownership diagnostic 종결로 판정하지 않음.
- 다음: Verify/release gate 실패 여부 및 probe ownership 원인 확인, PG/native journal 계약 교차검토, nested job 실패 복구. RELEASE_BLOCKED 유지. 출시/태그/패키지 게시/운영 DB 변경 없음.

### 21차 PostgreSQL/MySQL durable journal 교차 감사 및 중첩 복구 (기준 7e30d9ca)
- db68c138 RUN-10/11: MySQL nested worker의 pure(effect none/빈 access) WORKER_FAILED와 새 managed job의 worker 시작 전 실패에 각각 retryablePure/retryableBeforeInvoke marker를 저장. digest 일치 후 동일 FAILED row만 PENDING 재개. 이전 실행이 불확실한 managed child의 후속 spawn 실패는 기존 intent 유지. 일반 managed 실행 중 실패나 COMMIT_UNKNOWN을 안전 재시도로 확대하지 않음. 최종 UPDATE PENDING 조건 및 affected rows 검사, marker 단위 회귀 추가. 7e30d9ca Service semantic conformance의 rustfmt diff 4곳 교정.
- 183b16f7 SEC-13/14, RUN-10/11: PG HTTP settlement 전에 lease뿐 아니라 active authorization chain과 implementation 재검증. query-only integration은 MySQL과 같이 동일 digest로 재실행 가능하게 하고 InvalidQuery를 BAD_VALUE로 분류. 일반 mutation의 unresolved intent 차단 및 webhook stable ID 유지. query marker 허용 범위 회귀 추가.
- 9355107c CI 최종 14 success/2 cancelled(Verify, Release Gate). beacd7f1 CI는 문서 후속 push로 취소. 7e30d9ca CI에서 포맷 실패 확인, 새 두 코드 커밋의 fmt/build/clippy/실DB/실worker fault injection은 미검증. PG native Redis/Mongo durable dispatch는 이번 비교의 공통 경로가 아니며 신규 기능을 추가하지 않음.
- 다음: 최신 head CI 결과 기준 실제 실패 우선 처리. nested worker spawn/실행 중단 및 HTTP auth revocation fault-injection을 실DB에서 검증. RELEASE_BLOCKED 유지, 출시/태그/패키지 게시/운영 DB 변경 없음.

- SEC-12/14/15, RUN-09/12: PostgreSQL durable effect lease lock/budget now includes owner fence consistently with Store heartbeat and settlement; run deadline checked before row lock and again in post-lock remaining time. Isolated temp-table DB regression checks wrong owner, epoch and lease/attempt/run deadline expiry. No retry policy expansion; new CI pending.

- RUN-09/10/12, SEC-14: extend the owner/deadline fence from 9857d1f0 to every PostgreSQL managed effect final COMMIT, including HTTP response settlement (success/safe failure/unknown), nested job results and relational rejection journals. Lease expiry during the last SQL statement leaves the transaction uncommitted; existing external uncertainty and retry policy remain intact. Add real PostgreSQL test of live commit and deterministic expired-attempt rollback. New CI pending.

- RUN-09/12/13: cap PostgreSQL terminal job/cancel settlement COMMIT acknowledgement wait at the existing five-second settlement SQL bound. A missing/error acknowledgement uses the exact existing OutcomeExpectation reconciliation; the timed-out pooled connection is discarded by Drop, not reset/reused. Do not reclassify uncertain COMMIT as a business retry or cancellation success. Added async positive/error/stalled ACK regression. Other pre-COMMIT database round trips are not bounded by this helper; live network fault injection remains pending.

### PostgreSQL/MySQL durable outage recovery follow-up (2026-12-11)
- Exact base f968dfc1: 11/16 workflows succeeded, 5 failed (Service semantic conformance #581, SDK semantic end-to-end #571, Object storage #1133, Verify #1211, Release Gate #593). Service/SDK/Verify/Object storage logs identify durable.rs rustfmt; Verify also recorded an intermittent Linux probe leader ownership failure (waitid=NotChild while draining_pipes). No weakening of the ownership assertion or process-kill fence.
- d538fe06: apply the CI-reported one-line rustfmt correction to the live effect commit fence test.
- 903b33ac RUN-09/12/13, JOB-08: bound each PostgreSQL terminal settlement attempt to 20 seconds, retain existing 5-second COMMIT ACK and three-attempt/backoff limits. A deadline before COMMIT is a settlement transient; after a possible COMMIT it preserves exact OutcomeExpectation, including cancellation and output. No extra business retry or lease extension. Added classification regression; live network fault injection remains pending.
- fa986ece RUN-09/12, JOB-01/07: match the PostgreSQL 12-second heartbeat outage deadline in MySQL, including a stalled database call rather than only returned errors; preserve immediate lease-loss rejection and existing journal policy. Added async pending/success/lease-lost regression. MySQL terminal settlement and commit reconciliation still need separate cross-adapter review.
- New code CI not yet verified; no local Rust toolchain in this environment. Next: fixed-head fmt/build/Clippy, PostgreSQL/MySQL real network failure and journal reconciliation, Linux probe ownership root cause. RELEASE_BLOCKED unchanged; no DONE promotion or release operation.

### Durable terminal recovery and SDK regression follow-up (2026-12-11)
- Exact base a2d570f3: 14/16 workflows passed, including Service semantic, SDK semantic E2E and Object storage. Verify run 48712904339 / job 149740363353 and Release Gate run 48712904239 / job 149740359428 failed at the broad regression; both logs identify stale SDK hardening fixtures at lines 70 and 87. Verify also records the Linux probe leader ownership failure (waitid=NotChild while draining_pipes). Do not weaken receipt validation or ownership tests.
- 23c22308 (SDK): restore changed/unchanged partitions in two legacy mock successful write receipts; add assertion that a different successful write leaves the first uncertain key pending. Existing exact key reuse assertions remain. No production SDK behavior change.
- 19047408 (RUN-09/12/13, JOB-07/08): MySQL terminal settlement now has three bounded attempts with backoff (20s each; 5s COMMIT ACK), captures the exact post-update receipt under its transaction lock, and reconciles possible COMMIT only against owner-filtered state, epoch, attempt, cleared lease owner, stored output and error. A stalled or lost acknowledgement is not a business retry; an unprovable outcome remains COMMIT_UNKNOWN. Remove redundant post-worker admission round trip; successful results still undergo grant/lease/operation authorization checks inside the outcome transaction. Extend existing real-MySQL fixture with matching, wrong-attempt and wrong-output receipt checks. Live network fault injection still pending.
- 9f24ead3 (RUN-12/13, JOB-08): PostgreSQL cancel-after-retry reconciliation compares the retained database error separately from the current cancellation metrics code; stale attempt and incorrect error remain rejected. Add actual PostgreSQL store retry/claim/cancel/acknowledge receipt regression. No cancellation or public error semantics change.
- b7774745 and 1d60953c apply exact rustfmt changes reported by intermediate Service semantic runs 48723829078 and 48724046466. New code is not yet fully compiled or verified; no Rust toolchain in this execution environment. Next: verify latest exact SHA, address any compile/Clippy/regression failures, investigate Linux probe ownership root cause without loosening the process identity fence, and test actual acknowledgement-loss/network-stall recovery on both adapters. RELEASE_BLOCKED remains; no DONE promotion or release operation.

### CI evidence correction and durable admission/acknowledgement fault coverage (2026-12-11)
- **Correction to prior Linux ownership entries:** Verify job 149740363353 ran the diagnostic-off fixture successfully (04:27:22Z), the unmodified ownership test successfully (04:27:27Z), then an intentional early-wait mutation. The 04:27:35Z NotChild panic is the expected mutation rejection, not a spontaneous failure. The workflow restored the file and later normal ownership tests passed (04:27:43Z, 04:41:04Z). The broad regression actually failed at the two SDK hardening receipts. Do not weaken or redesign the ownership fence on this evidence. This supersedes the previous entries characterizing these specific logs as intermittent production-code failures.
- ad639517 (RUN-12/13, JOB-08): add real PostgreSQL TCP proxy regression for terminal settlement COMMIT acknowledged by server but response dropped, versus COMMIT withheld before transmission to DB. Both are uncertain to the caller, but only the first exact stored outcome matches; the other can finish using the same live lease without worker reinvocation. This is a Store/receipt integration test, not yet proof of the entire production dispatch loop under network faults.
- ac815212 (RUN-09/12/13, JOB-01/07/08): bound PostgreSQL admission wait using the existing 12s heartbeat outage budget; route pre-worker admission/spawn errors and post-stop outcomes through the same fenced, bounded settlement path. Previously early errors bypassed pending-effect and cancellation checks and used unbounded autocommit state updates. Preserve lease/owner/epoch checks and existing journal policy; no new business retries.
- ffb94eb2 (RUN-09, JOB-01): bound MySQL admission to the same 12s budget; the worker is not launched on timeout, and existing bounded settlement handles the resulting error.
- a2d570f3 remains the latest fully evaluated 14/16 baseline known here. Intermediate 4066541e CI recorded concurrency and Linux cgroup success before subsequent pushes canceled the other jobs. Latest code compile/fmt/Clippy and real database tests are not yet verified. Next: evaluate one fixed head; resolve actual CI failures, add MySQL real acknowledgement-loss and cancellation/network-stall tests, continue SEC/EXEC and DATA backlog. RELEASE_BLOCKED unchanged; no release or DONE promotion.

### Fixed-head CI diagnosis and MySQL managed-effect commit fence (2026-12-11)
- Exact 416b61ed: 14/16 workflow successes. Verify run 48724889758 / core job 149780030878 fails at MySQL migrate service CLI all-target Clippy (two collapsible_if diagnostics in mysql_jobs.rs). Release Gate run 48724890476 reports full-regression failure; its nested regression log has not been inspected. The original Linux ownership test passed at 06:03:55Z and 06:04:10Z; the 06:04:02Z NotChild failure is the deliberate early-wait mutation rejection, with fixture cleanup confirmed. No worker safety check was weakened or changed.
- 92797e5b: combine settlement receipt guards into a let-chain, preserving lazy lookup, exact receipt comparison, and lease-lost semantics; no retry policy change.
- bcd37193 (RUN-09/12, SEC-14, JOB-07/08): require run_deadline in MySQL locked_lease, matching the store live predicate. Route all 19 JobHost commit sites through a final lease/deployment/implementation check: relational writes and their journals, managed event/message/file operations, external HTTP/Mongo/Redis intent and outcome records, nested jobs, and read/replay paths. Existing owner and epoch predicates remain. Add a real-MySQL fixture regression that expires the run deadline inside a transaction after admission and verifies rejection plus rollback of an attempted mutation. This is a pre-COMMIT fence, not a guarantee that a network-stalled COMMIT completes before deadline or that a previously sent external effect is undone.
- Source diff and main push confirmed. No local Rust toolchain or direct GitHub network access; new fmt, build, Clippy, fixture and full gate outcomes remain pending. bcd37193 CI was queued/in progress when observed. No DONE promotion, release, tag, package publication, or production DB changes.
- Next: fixed-head CI and the new MySQL rollback regression, real MySQL ACK-loss / COMMIT-withheld / cancellation-stall coverage (PostgreSQL proxy is protocol-specific), remaining DATA/SEC/EXEC items. Keep RELEASE_BLOCKED until all gates and independent evidence pass.

### Cross-adapter managed commit fencing and MySQL network fault regression (2026-12-11)
- Exact base 416b61ed: 14/16 main workflows passed. Verify 48724889758 / job 149780030878 failed on two MySQL settlement Clippy collapsible-if diagnostics. Release Gate 48724890476 failed at full-regression (its underlying detailed log was not retrieved). Verify's normal probe leader ownership test passed at 06:03:55Z; the 06:04:02Z NotChild panic was the intentional early-wait mutation rejection, and the restored isolation suite passed 22/22. Do not alter the ownership fence or treat the mutation failure as an independent production regression.
- 92797e5b: collapse settlement receipt matching without changing its semantics.
- bcd37193 (RUN-09/12, SEC-14): include run_deadline in MySQL's locked lease validation, and recheck owner/epoch/lease/attempt/run deadline and deployment/implementation immediately before managed callback COMMITs (relational, event/file/message, native, HTTP, nested, read/replay). Add transactional expired-run-deadline rollback regression. A final SQL check is not an atomic wall-clock guarantee of when COMMIT completes; external effects already sent remain subject to the existing uncertainty policy.
- 45a0b725, fa6328e8, 68d14920 (RUN-12/13, JOB-08): extend the existing live MySQL service fixture with a loopback-only packet-framed fault proxy. Withhold a real server COMMIT OK packet and check exact receipt reconciliation/mismatch; withhold the client COMMIT itself and verify the production settlement loop completes the same lease without another business attempt; drop cancellation COMMIT acknowledgement after retry and assert CANCELLED, attempt 2 and retained error. Fault activation is asserted, not inferred from an error. Existing database-contracts workflow explicitly invokes this fixture. No production TLS or retry-policy changes.
- New Rust fmt/Clippy/build and real MySQL execution have not yet completed at this head; local Rust toolchain unavailable. MySQL network stall and MariaDB fault coverage remain open. Keep main fixed for CI evidence rather than repeatedly canceling runs with speculative changes. No DONE promotion, release, tag, package publish, or production database operation; RELEASE_BLOCKED remains.

### MySQL settlement uncertainty and actor binding follow-up (2026-12-11)
- Exact base e5f74df9: Database contracts 48727690332 succeeded. MySQL/MariaDB fences job 149789132919 explicitly ran the updated live MySQL service fixture at 06:26:27–37Z; its 1/1 pass covers both real COMMIT network cuts, cancellation ACK loss after retry, receipt mismatch, deadline rollback and normal effect replay. The separate MySQL and MariaDB store suites passed oversized terminal outcome and lifecycle tests. PostgreSQL runtime-role job succeeded. This does not establish MariaDB service-level wire fault coverage or full dispatch-loop correctness.
- Service semantic 48727690558 and Verify 48727690312 report exactly two rustfmt differences in mysql_jobs.rs; SDK 48727690508 failed at its format/Clippy gate. Release Gate 48727690401 failed at full-regression; underlying detailed artifact not retrieved. b1f5494f applies the two observed formatting changes. The intentional early-wait mutation continues to reject, not a new production failure.
- d179ead6 (RUN-12/13, JOB-08, EXEC-11): when a prior settlement COMMIT is uncertain, later deployment/principal/lease refusal cannot replace COMMIT_UNKNOWN; a definitely rejected/not-sent commit does not create a new uncertain receipt. Preserve any prior receipt, reconcile exact outcomes only. Extend the live MySQL fault proxy to withhold a successful COMMIT response while leaving TCP open 30s; the fixture requires recovery after the five-second ACK budget but within 15s, SUCCEEDED, attempt=1 and original output. Added a classification unit test. No worker reexecution or retry policy expansion.
- 8717221e (SEC-05, EXEC-03): centralize cached public actor ID comparison in MySQL JobHost active-chain authorization, before callbacks and after external results. A mismatch rejects before mutation or journal claim; numeric-actor fixture injects a mismatched cached identity and checks no mutation/journal row and read reauthorization rejection. Actual UUID mapping-change race and atomic external-provider authorization are not established.
- New changes are source-reviewed and pushed; no local Rust toolchain, latest exact-SHA fmt/Clippy/live DB runs pending. Keep release blocked and do not promote checklist items until all acceptance evidence exists.

### Unified durable admission and actor-bound settlement (2026-12-11)
- ed7a5d89 (SEC-05, EXEC-03, RUN-09/12): MySQL admission refreshes its lease before commit; heartbeat and successful settlement compare the admitted public actor identity against the current identity. Extend the live numeric-actor fixture with a mismatched cached identity, heartbeat refusal and terminal authentication failure without output. This is not proof of a real UUID remapping race. 5270b5d7 applies the exact remaining MySQL rustfmt diff from Service semantic run 48729564653 / job 149795289614. That head's concurrency and Linux cgroup tests passed; database and full release jobs were canceled before completion.
- 8f1ad5ee (SEC-05, SEC-14, RUN-09/12/13, JOB-01/07/08): PostgreSQL dispatcher commits the claim and leaves admission to the bounded worker-side path, rather than applying a second pre-dispatch guard and directly settling errors without checking cancellation or effect journals. Malformed stored grants enter the common settlement path without spawning a worker. Admission refreshes the lease before commit; heartbeat rechecks lease, implementation and root authorization. Nontransient refusal cannot erase unresolved effects or a previously observed COMMIT_UNKNOWN; transient database errors and ownership loss retain their existing non-decision semantics. Add a unit regression across four refusal codes.
- d4cdf313 (RUN-12/13, JOB-08, SEC-05): extend the existing live PostgreSQL HTTP job integration test in both Node and Python with three recovered-job admission scenarios (revoked principal with pending journal, malformed stored grant with pending journal, malformed grant without pending journal). A delayed job is seeded with prior-attempt metadata; the actual dispatcher must settle attempt 2 without reinvoking the provider, without output, and with pending journal preserved. This is a constructed recovery state, not a real network interruption. Provider call count must remain unchanged.
- New tests and changes have been pushed, but exact-head CI is pending; no local Rust toolchain, no claim of compilation, fmt/Clippy success or live test pass. Heartbeat authorization/implementation checks add DB and local digest work; latency and load regression still require measurement. Do not promote any checklist row or change RELEASE_BLOCKED until evidence passes. No release, tag, package publication, or production DB operation.
- Next: keep a fixed head for CI; resolve confirmed fmt/build/Clippy and live failures, then complete cross-adapter full-dispatch commit uncertainty and remaining SEC/EXEC/DATA checks.
