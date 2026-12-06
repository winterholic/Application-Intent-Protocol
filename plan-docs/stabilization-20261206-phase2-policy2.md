# Phase 2 보안/정책 안정화 2차 (2026-12-06)

기준 main: 09a7dfc8c49df0354a2a9b1cea98d379fa528b44. [이전 기록](stabilization-20261206-phase2-policy1.md). 출시/패키지 게시 없음.

## 변경

- SEC-06 — f66bc536: relational write extension의 worker dispatcher가 Mongo/Redis 종류만 검사하고 실제 대상의 grant 검사를 host 구현에 위임하던 경계를 보완했다. 기존 job의 정확한 Mongo grant / 정확한 Redis key 또는 허용 prefix 검사기를 재사용한다. 기존 ExternalEffects host의 별도 검사는 유지. 다른 collection/key는 host dispatch 전 거절하며 poison 처리와 rollback 경로를 유지한다.
- SEC-06/07 — f66bc536, b05ed914: PostgreSQL durable Host가 중첩 job에서 최상위 lease의 operation/input만 반복 인가하던 경로를 수정. root 및 활성 ancestor/child의 실제 입력을 보존하고 매 dispatch 및 child 결과 기록 전에 authorize_chain을 실행한다. lease/contract/implementation fence와 effect key/journal을 변경하지 않았다. root와 child capabilities도 true 값만 수집하도록 worker 검사와 일치시켰다.
- SEC-07 — b05ed914: 같은 공개 Ticket의 서버 선언 folder 출처를 Copy로 복사하는 compose와 직접 입력 bundle create를 같은 PG HTTP 시험에서 비교하도록 추가. 보이는 Folder 참조는 양쪽 성공, 보이지 않는 Folder의 직접 입력은 MISSING_TARGET, 기존 서버 선언 복사는 성공한다는 현재 코드 경로 기반 예상 결과를 회귀에 기록. 실제 DB 실행 전에는 확인 완료로 간주하지 않는다. server-delegated reference 정책을 이번에 임의 변경하지 않았다.

## 검증

- GitHub main 반영 성공. 외부 대상 grant mock 회귀 3개, authorize_chain의 정상/각 단계 거절/잘못된 실제 입력 회귀, 직접/bundle vs compose PG HTTP 비교 추가.
- 이전 HEAD 09a7dfc8 및 신규 코드 HEAD b05ed914의 push workflow는 조회 시 16개 queued. 현 환경에서는 Rust/PG 실행 불가. 테스트 코드를 추가했을 뿐 통과한 것은 아니다.
- 실행 대상: cargo test --manifest-path spikes/spike-v4-worker/Cargo.toml --locked an_external_write_requires_the_specific_collection_or_key_grant_before_host_dispatch; cargo test --manifest-path spikes/spike-v6-transport/Cargo.toml --locked nested_authorization_rechecks_each_policy_and_actual_input; 해당 crate의 expr_compose_bundle_http, job_data, durable, relational_worker_bridge 통합 시험 및 fmt/clippy. 이전 패키지의 CI 실패 수리 우선.

## 남은 감사

- PostgreSQL 중첩 job의 실제 정책 변경 중간 시점과 worker가 ACCESS_DENIED를 catch하는 경우는 full E2E로 확인 필요. 이미 커밋된 개별 effect를 취소하는 변경은 아님. 외부 송신과 재인가 사이의 TOCTOU, read transaction과 lease 시점은 별도 조사.
- MySQL job adapter에 같은 정책 경계가 있는지 미조사. 현재 1.0 지원 범위 내 PostgreSQL 우선.
- 일반 read extension의 reads 생략 시 공개 read 전체를 허용하는 기존 계약은 그대로 둔다. 작업별 권한을 선언적으로 제한하는 의미 변경은 보류.
- Compose 참조 복사: 현재 예상 동작의 PG 확인 이후, 명시적 server-delegated source와 호출자가 선택한 참조의 가시성 규칙을 정해야 한다. 기존 소비자/fixture 영향 없이 가능한 옵션부터 검토.
- SEC-01/02 공개 count, SEC-03 숨은 제약 노출, SEC-04 외부 기본값 정책의 의미 변경은 소유자 결정 대기. SEC-06/07 전수 감사 완료 아님.

출시, 패키지 게시, 운영 DB 변경 없음.
