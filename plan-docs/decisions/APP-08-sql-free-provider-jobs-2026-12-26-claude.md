# APP-08 SQL 없는 업무: 제공자 import 잡의 재시도, 비용, 권한 계약

- 날짜: 2026-12-26 (창시자 승인: 권고 설계를 새 공개 계약으로 구현해도 된다)
- 범위: 시험과 fixture만(`spikes/spike-v6-transport/tests/job_provider.rs`, `fixtures/job-provider*`, `worker-jobs-linux.yml`의 시험 목록). 엔진 코드, DSL, wire는 바뀌지 않는다. 이미 있던 동작을 사실로 고정하고 문서화한다.

## 결정(계약으로 고정한 동작)

1. **재시도 비용은 시도 수에 비례하고 그 이상이 아니다.** 한 시도는 선언한 provider 효과를 시도마다 다른 effect key로 최대 한 번 보낸다. 시도 1의 503이 journal에 남아도 시도 2의 응답으로 재생되지 않는다(키가 다르다). 같은 enqueue key의 재요청은 provider도 파일 저장소도 건드리지 않는다.
2. **파일 출력은 run 범위의 안정 키로 저장된다.** 같은 run의 시도 1이 쓴 `stage-v1`을 시도 2가 같은 내용으로 다시 쓰면 파일은 하나다. 같은 키에 다른 내용은 `WIRE.IDEMPOTENCY_MISMATCH`(fixture를 처음 잘못 쓴 곳에서 실제로 관측)로 닫힌다. 재시도에서 달라지는 값(시도 번호 등)을 내용에 넣지 않는다.
3. **정리는 즉시 삭제가 아니라 만료로 한다.** 끝내 실패한 run이 남긴 파일은 settlement에서 지우지 않는다. 실패한 run이 읽을 만한 산출물을 남겼을 수 있고, 삭제는 호출자가 모르는 데이터 손실이기 때문이다. 대신 모든 잡 출력의 `expires_at`은 run deadline + 1일이고, collector sweep이 만료분을 회수하며, 그 사이에도 소유 principal의 quota(파일 수·바이트)에만 계산된다. 시험이 만료 범위와 소유자 격리, 다른 principal의 비용 0을 단언한다. 즉시 삭제가 필요하면 정의가 아니라 worker가 같은 키로 덮어쓰거나 만료를 기다리는 것이 계약이다. 이 선택은 이번 승인으로 정했고 바꾸려면 새 결정이 필요하다.
4. **권한은 선언한 `access`로만 열린다.** 선언하지 않은 endpoint나 bucket을 쓰려는 잡은 `WIRE.ACCESS_NOT_DECLARED`로 실패하고 아무것도 보내거나 저장하지 않는다. 업무 규칙 거절(`ctx.reject`)은 `WIRE.EXTENSION_REJECTED`, 재시도 없음, 산출물 없음이다.
5. **SQL 없는 앱이다.** 정의에는 `actor principal`뿐이고 시험이 업무 테이블 0개를 단언한다.

## 한계

- PostgreSQL과 Node/Python worker만 증명했다. MySQL 서비스 경로의 managed 파일·잡 조합에는 같은 시험이 없다(기능 카탈로그의 adapter 열이 정본이다).
- Provider는 loopback fixture이고 실제 계정이나 과금되는 제공자를 쓰지 않았다. 비용은 provider 호출 수, 저장 바이트, quota 귀속으로 측정했고 금액이 아니다.
- worker CPU·메모리 한도(cgroup)는 이 시험의 대상이 아니다. 기한 강제는 기존 `job_convert`가 증명한다.
