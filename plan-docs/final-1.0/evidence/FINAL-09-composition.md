# FINAL-09 기능 조합과 업무 흐름 완결성

Track C, 2026-12-27. 시험 커밋 `da87735c`(다섯 흐름), 이후 `a623df6a`, `47039243`(Linux 단계 확장). 모두 main에 push했다.

## 방법

모든 흐름은 `product/test-support/service-fixture.mjs`의 `startFixture`로 시작한다. 이 픽스처는 공식 CLI(`aip service check / gen / init / principal bind / serve`)만 호출하고 `serve` 프로세스가 worker(Node 또는 Python, 샌드박스 아래)를 띄운다. Store 직접 호출이나 시험 쪽 orchestration은 쓰지 않았다. 클라이언트는 설치형 TypeScript SDK(`product/sdk/index.ts` + `aip service gen`이 만든 binding)와 Python SDK(`product/python/aip_sdk` + 생성된 `binding.py`)다. 도메인은 일반 합성 도메인(Order, Request, Document, Item 등)이고 외부 제공자는 시험이 여는 로컬 HTTP fake다.

공통 보조 코드는 `product/tests/final-support.mjs`(`tsClient`, `pythonRun`, `fakeProvider`, `sseSubscribe`, `until`)이고 픽스처에는 `restart({signal})`, `addInstance()`, `workersConfig`를 더했다(추가만, 기존 시험 4개 재실행 통과).

## 시나리오별 결과

| # | 시나리오 | 시험 파일 | 결과 |
|---|---|---|---|
| 1 | 데이터 생성, 비동기 job, 상태 전이, 이벤트 전달 | `product/tests/final-flow-job-events.test.mjs` | 통과. 소유자 SSE가 `started`, `finished` 두 이벤트를 id 1, 2로 받고, 타인 SSE는 0건, 타인의 status/result는 `NOT_FOUND`. Python SDK가 같은 key로 같은 job id를 본다 |
| 2 | 외부 작업(fake provider), 결과 반영, 실패 복구, 재시도 | `final-flow-external-effect.test.mjs` | 통과. 제공자 장애 3회 뒤 job은 OPEN으로 끝나고, 새 round key로 다시 보내면 PAID가 되며 제공자 청구는 1회. 거절은 DECLINED. 제공자가 답한 직후 worker가 `process.exit(1)`해도 journal에서 이어져 제공자는 1번만 호출됨 |
| 3 | 파일, 처리 job, 권한 변경, 결과 조회 | `final-flow-file-permission.test.mjs` | 통과. 공유 철회 뒤 상대의 읽기는 빈 결과이고 구독 snapshot에서 행이 사라진다. 파일과 job은 처음부터 소유자 전용. 운영자 `principal revoke` 뒤 jobs.status/result, files.get, events.read가 모두 `UNAUTHENTICATED`. 재바인드해도 옛 토큰은 살아나지 않는다(`min_iat`) |
| 4 | 긴 승인, 담당자 변경, 서비스 재시작, 이어서 진행 | `final-flow-approval-restart.test.mjs` | 통과. `wait` 중에 담당자를 바꾸고 `SIGKILL` 재시작한 뒤, 옛 담당자는 `NOT_FOUND`, 새 담당자의 signal이 받아들여져 finalize job이 돌고 Request가 APPROVED가 된다. 늦은 signal은 `NOT_FOUND` |
| 5 | 트랜잭션, outbox, 외부 전달, 중복 방지 | `final-flow-outbox-delivery.test.mjs`(2개) | 통과. 롤백된 묶음은 outbox 행을 남기지 않는다. 인스턴스 둘과 `SIGKILL` 재시작을 거쳐도 이벤트당 정확히 1번 전달(4건). 같은 key 재생은 outbox 행을 늘리지 않는다. 제공자 응답을 잃으면 job은 `UNKNOWN`으로 멈추고 자동 재전송이 없으며, 이른 `jobs retry`는 `EFFECT_UNKNOWN`으로 거절. 운영자가 `jobs effects settle`한 뒤에야 `jobs retry --id`가 journal에서 완료하고 제공자 호출 수는 그대로 |

## 막히거나 마찰이 있었던 지점(결함 아님, 계약 사실)

1. **효과 journal은 5xx 응답도 key에 확정한다.** 같은 effect key로 다시 보내면 503이 영원히 재생된다. 재시도는 round별 key를 앱이 만들어야 한다. `ctx.job.attempt`는 있지만 worker가 죽은 뒤에는 믿을 수 없어 입력에서 파생한 round key를 썼다. 우회책이며 지원 상태는 "확장 코드가 key를 설계해야 함"이다. 계약을 바꿀 사안이 아니므로 문서화만 제안한다(결정 필요 항목 참조).
2. **TypeScript SDK에는 단독 `create`가 없고 `bundle`만 있다.** Python은 `create_<resource>`가 있다. 흐름은 막히지 않으나 두 SDK의 표면이 다르다.
3. **SSE와 `events.read`의 payload에는 이벤트 종류가 없다.** `ctx.events.publish(stream, key, payload)`의 두 번째 인자는 idempotency key이지 type이 아니다. 앱이 payload에 종류를 담아야 한다.
4. **승인 대기 중 담당자 변경**은 정의에 `allow exists Request where id = input.request and assignee = actor`를 쓰면 signal 시점에 평가되어 동작한다. 별도 기능이 필요하지 않았다.
5. **TS SDK 읽기 cache는 서버가 선언한 `maxAgeMs`(최대 1초) 동안 권한 변경을 가릴 수 있다.** 서버 쪽은 다음 요청부터 반영한다. 시험은 이 상한을 명시적으로 확인한다.
6. **fake provider는 시험이 소유한다.** 실제 제공자 성공으로 세지 않는다. 로컬 URL을 쓰려면 `allow_loopback: true`가 필요하다.
7. **job이 소유자 범위에 principal의 revocation generation을 포함**하므로, 폐기 뒤 재바인드된 principal의 옛 job과 파일은 접근할 수 없다. 의도된 보안 동작이다.

이 시험을 만드는 동안 제품 코드의 결함은 발견하지 못했다. 그래서 일반 실행 계약이나 안전 확장 경계의 수정은 없다.

## 실행한 명령과 결과(macOS, 로컬 PostgreSQL 17, 포트 55730)

```
source /private/tmp/aip-final-c-env.sh   # PATH, CARGO_TARGET_DIR, AIP_BIN, AIP_TEST_DATABASE_URL
node --test product/tests/final-flow-*.test.mjs
  final-flow-approval-restart   ok 1587ms
  final-flow-external-effect    ok 3110ms
  final-flow-file-permission    ok 2151ms
  final-flow-job-events         ok 1185ms
  final-flow-outbox-delivery    ok 2/2 (5.3s, 3.0s)
node --test product/tests/rollout-gates.test.mjs product/tests/semantic-chain.test.mjs   # 픽스처 변경 회귀 확인
  ok 4/4
```

## Linux

`.github/workflows/worker-jobs-linux.yml`의 "Run installed product SDK smoke" 다음에 단계 "FINAL-09 composed business flows on the official CLI"를 추가했다. 다섯 흐름과 FINAL-05의 `final-authz-lifecycle`, `final-authz-declarative`를 `--test-concurrency=1`로 돌린다. Bubblewrap 경로에서 같은 시험이 도는지가 목적이다.

디스패치 결과(`gh workflow run worker-jobs-linux.yml --ref main`, Bubblewrap 샌드박스):

- run `52065010763`(SHA `47039243`): 해당 단계 `success`(36초), run 전체 `success`. 이 SHA의 `final-authz-lifecycle`은 8개 시험이었다.
- run `52067226710`(SHA `42561932`, 이후 추가한 account-state와 쓰기 확장 정지 시험 포함, 모두 `02a2721a` 이후): 해당 단계 `success`(38초). run 전체의 결론은 이 문서를 쓸 때 아직 `in_progress`였다. 다른 단계의 결과는 이 증거의 범위가 아니다.

## 하지 않은 것

- MySQL 경로의 같은 흐름. 공식 job store 지원이 PostgreSQL뿐이라(SUPPORT 17행) 범위에서 제외했다.
- 실제 외부 제공자, 실제 메일 전달. fake로 대체했고 이를 성공으로 세지 않았다.
- Windows. 지원 대상이 아니다.
