# SEC-12 요청 한도·quota 확장 구현 증거

설계: `plan-docs/decisions/SEC-12-rate-policies-2026-12-26-claude.md`. 커밋: d72496d9.

## 구현
service.json `rate_policies`(최대 7개): scope(principal|tenant|global), routes, actions, unit(request|cost), limit, window_ms. `aip_rate_limits`의 `check_weighted`가 여러 scope를 정렬해 한 transaction에서 all-or-none으로 차감하고(한도 초과 weight는 창을 건드리지 않고 거절), 두 단계(route, 요청 검증 뒤 action)에서 적용한다. cost는 planner 비용(`plan_read_with_wire(...).cost`). 상태가 DB에 있으므로 여러 인스턴스가 한 한도를 공유한다. DDoS는 프록시 몫.

## 시험
- `crates/aip-execution/tests/rate_limit.rs`(8 passed): 가중 원자 차감 포함.
- `spikes/spike-v6-transport/src/admission.rs` 단위 11 passed(정책 검증).
- `tenancy_http.rs`: tenant/route/action 정책, 2개 인스턴스 공유, 동시 경쟁, 정책 변경 뒤 revoke, cost cap.
- `crates/aip-service/tests/rate_policy_config.rs`(2): 선언 검증과 MySQL `RATE_POLICY_UNSUPPORTED`.

## 한계
MySQL 미지원, 고정 창 경계에서 최대 2배 순간 허용.
