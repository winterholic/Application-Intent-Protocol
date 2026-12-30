# SEC-12 요청 한도 정책 확장 설계 결정

상태: 구현됨(PostgreSQL). 승인: 창시자 2026-12-26(새 계약 승인, 열린 선택은 담당 에이전트가 결정). 구현 증거: `plan-docs/backend-capability/sec12-rate-policies-impl-2026-12-26-claude.md`.

## 문제

기존 한도는 principal과 route class별 고정 창 하나다. 수용 기준은 tenant·route·action 정책, 분산 정책, 다중 instance, 경쟁, 폐기, 비용 상한이다. DDoS는 proxy의 몫이다.

## 선택한 설계

1. `service.json`의 `rate_policies`(최대 7개)가 `rate_limit` 위에 더해진다. 항목: `name`, `scope`(`principal`·`tenant`·`global`), `routes`, 선택 `actions`, `unit`(`request`·`cost`), `limit`, `window_ms`. 알 수 없는 키·scope·unit·route는 시작 거부다. 새 DSL이나 wire 변경이 없다.
2. 저장소는 기존 `aip_rate_limits`(PostgreSQL)다. 모든 instance가 같은 행을 쓰므로 분산 정책이 곧 다중 instance 정책이다. 새 테이블·migration이 없다.
3. admission SQL을 가중치로 일반화했다: `INSERT ... ON CONFLICT DO UPDATE ... WHERE reset_at<=now OR used+weight<=limit`. 한 호출이 최대 8개 scope를 정렬된 순서로 한 transaction에서 처리하며 하나라도 넘으면 전부 롤백한다(데드락 방지와 all-or-none). 가중치가 한도보다 크면 창을 만들거나 건드리지 않고 거절한다(한 요청이 scope를 잠그지 못함).
4. 두 단계다. route 단계(기존 위치: 인증·tenant 확인 뒤, 본문 처리 전)가 principal 한도와 본문이 필요 없는 정책을 함께 센다. action 단계(요청 검증 뒤, DB·worker 실행 전)가 `actions`나 `cost`를 쓰는 정책을 센다. action은 `Resource.transition`, `Resource.$create|$compose|$upsert`, extension·operation 이름, read resource, 집계이며 묶음은 단계 수만큼 가중치다.
5. 비용 단위는 read 계획의 `cost`(기존 `budget.cost`와 같은 단위)다. 계획에 실패하는 요청은 청구하지 않는다(핸들러가 자기 오류를 낸다).
6. `tenant` scope는 SEC-02의 활성 tenant를 쓴다. `tenancy` 설정 없이 쓰면 시작 거부, tenant 없는 요청은 그 정책에서 세지 않는다(그런 요청은 scoped 행에 닿지 못하며 principal 한도는 여전히 적용).
7. 실패는 닫힌다. 저장소 오류는 `503 WIRE.DB_UNAVAILABLE`, 한도 초과는 `429 WIRE.RATE_LIMITED`와 `Retry-After`. 인증·tenant 확인에서 거절된 요청은 창을 쓰지 않는다. 폐기된 principal은 남은 한도를 쓰지 못한다.
8. MySQL: 한도 저장소가 PostgreSQL에 있으므로 `rate_policies`는 `RATE_POLICY_UNSUPPORTED`로 시작 거부(MySQL `rate_limit`은 기존대로 꺼짐 상태 유지).

## 기각한 대안

- token bucket·sliding window: 저장 구조와 경쟁 증명이 바뀐다. 고정 창의 경계 2배 허용을 문서화하는 편이 단순하고 검증 가능하다.
- 정책을 정의 언어에 선언: tenant·비용 한도는 운영 사항이라 배포마다 다르다. 정의 fingerprint가 바뀐다.
- Redis 카운터: 새 인프라 의존. 이미 있는 PostgreSQL 행 잠금이 원자성을 준다.

## 호환성

`rate_policies`가 없으면 SQL 결과와 응답이 같다. 정책이 있는 배포도 wire code는 기존 두 개다.

## 한계

고정 창이라 창 경계에서 최대 2배가 순간 통과할 수 있다. 비용은 추정값이며 실제 실행 시간이 아니다. 요청당 가중치가 `u32`로 제한되어 한 정책의 `limit` 상한은 1,000,000이다. 네트워크 계층 DDoS는 reverse proxy 영역이다.
