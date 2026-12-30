# 실행 안정화 패키지 1 (2026-12-06)

기준 main: 2c195e587c8f040318190c8deaf0433458f2a694. 이전 [Phase 2 정책 감사](stabilization-20261206-phase2-policy2.md). 배포 및 패키지 게시 없음.

## 반영

- RUN-03/04/05 — c61c2a4b: PostgreSQL durable effect의 확인된 COMMIT 후 pool release/reset 오류가 성공이나 확정 거절을 DB_UNAVAILABLE로 덮지 않도록 수정. 서비스 enqueue, journal 성공 replay, effect 완료, 실패 journal, HTTP 완료 및 nested job 결과에서 해당 경계 수정. apply의 캐시 변경 통지가 reset 오류 때문에 누락되는 경로도 제거. reset 실패 시 pool 기존 구현은 연결을 버린다.
- RUN-03/04 — c61c2a4b: step_error/data_error가 COMMIT_UNKNOWN, DB_UNAVAILABLE, IDEMPOTENCY_MISMATCH를 일반 STEP_FAILED로 축약하지 않도록 보완. nested job의 journal FAILED replay도 최초 반환과 같은 data_error 경로 사용. 알 수 없는 코드는 여전히 일반 실패.
- SEC-06/07 — c61c2a4b: rollback 후 별도 트랜잭션으로 확정 거절을 기록할 때 활성 중첩 정책 및 구현 fence를 다시 확인.
- RUN-04/05 — d2a773d0: heartbeat 성공 뒤 pool reset 실패가 성공한 lease 연장을 가리지 않도록 수정. HTTP 및 nested job 의도 기록은 commit_effect로 확인하고 나서 실행. 결과 기록에도 같은 분류 사용. pending effect는 여전히 성공이나 맹목적 재시도를 막으며 명시적인 COMMIT_UNKNOWN은 덜 구체적인 EFFECT_UNKNOWN으로 덮지 않는다.
- 회귀 단위 시험: 중요한 error code 보존/알 수 없는 코드, pending journal과 worker 결과의 조합 5개.

## 검증 및 한계

- GitHub main 커밋 반영 확인. 이전 HEAD와 코드 HEAD의 CI는 조회 시 각각 16개 queued. Rust/PG 실행 결과 없음. 새 회귀 시험은 미실행이다.
- 권장: cargo test --manifest-path spikes/spike-v6-transport/Cargo.toml --locked --lib; 해당 crate의 durable_job_commit_loss, durable_commit_classification, durable_cancel_settlement, job_heartbeat, job_data 및 outbound_webhook 통합 시험, fmt/clippy.
- pool reset fault injection(확정 COMMIT 직후 DISCARD ALL 실패), 실제 nested effect COMMIT 손실, 캐시 통지 확인을 추가 실측해야 한다.
- 남은 RUN-01/02: 명시 대상의 prelock은 기존 정렬을 유지. where/effect의 실행 중 잠금 순서와 범위 잠금은 아직 감사 완료하지 않음. direct apply와 extension의 idempotency claim 순서 차이 검토 필요.
- 남은 RUN-04/05: nested job PENDING과 transient retry의 복구 계약, unknown HTTP 결과의 외부 확인/재시도, 권한 재검사와 외부 송신 사이 경계. 이번 수정은 분류와 확정 결과 보존이고 전체 recovery 설계 변경이 아니다.
- 사용자 승인 없는 공개 계약 변경, 운영 DB 변경, 출시/패키지 게시 없음.
