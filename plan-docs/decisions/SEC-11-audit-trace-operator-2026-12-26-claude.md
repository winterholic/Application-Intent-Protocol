# SEC-11 감사 행의 trace id와 운영자 유지보수 쓰기 감사 설계 결정

상태: 구현됨(PostgreSQL과 MySQL의 trace id, PostgreSQL의 운영자 행). 결정 권한: 창시자 승인 2026-12-26(감사 열 추가를 포함한 구현 위임). 증거: `plan-docs/backend-capability/res3-gaps-2026-12-27-claude.md`.

## 문제

수용 기준은 "actor/trace/key"를 요구한다. 감사 행에는 actor와 key가 있었지만 trace id가 없어 감사 행과 OTLP span, 요청 로그 줄을 id 하나로 잇지 못했다. 또 `aip service rekey`, `backfill-start`, `backfill-step`은 요청 밖에서 데이터와 키를 바꾸는데 감사 행이 하나도 남지 않았다.

## 선택한 설계

1. `aip_audit.trace_id`(PostgreSQL `text`, MySQL `VARCHAR(64) ascii_bin`, 모두 NULL 허용)를 추가한다. 값은 `aip_execution::trace_context::current_trace_id()`다. 요청에서는 호출자가 유효한 `traceparent`를 하나 보냈으면 그 trace id이고, 아니면 서버가 요청마다 만든 trace다. job은 enqueue한 요청의 trace를 `aip_jobs.trace_id`에서 이어받는다. 컨텍스트가 없는 호출(라이브러리, CLI)은 새 id를 만든다. 비어 있는 값은 쓰지 않는다. 이 id가 요청 로그 줄과 OTLP span의 `traceId`와 같은 값이다.
2. 감사 행을 쓰는 네 곳(전이 UPDATE, 삭제, 연쇄 삭제, 생성)이 같은 INSERT 문장에서 `trace_id`를 함께 쓴다. 별도 문장이 없으므로 롤백되면 감사 행도 없다.
3. `via = 'operator'` 행: `aip_audit.operator`(text)에 운영자 이름(`AIP_OPERATOR`, 없으면 로그인 이름)을 쓰고, DB가 인증한 역할은 `after.dbRole`에 쓴다. `actor_id`와 `target_id`는 NULL이다(`target_id`의 NOT NULL을 푼다). 전이 이름은 `$rekey.begin`, `$rekey.end`, `$backfill.provision`, `$backfill.start`, `$backfill.step`이며 `$`가 앞에 있어 선언된 전이와 충돌하지 않는다. `rekey`는 시작 행을 먼저 써서 기록할 수 없으면 실행하지 않는다. `backfill`은 데이터를 바꾸는 같은 transaction에서 쓴다.
4. 명령의 trace id는 `TRACEPARENT` 환경 변수(OpenTelemetry 환경 변수 전파 관례)가 유효하면 그것을 쓴다.
5. 운영자 CLI: `aip service audit list`에 `--trace-id`, `--via operator`, 출력 필드 `traceId`, `operator`를 더한다.
6. 새 열은 PostgreSQL에서 `ALTER TABLE ... ADD COLUMN IF NOT EXISTS`로, MySQL에서 정보 스키마를 조회한 뒤 `ADD COLUMN`으로 올린다(기존 `upgrade_job_columns`와 같은 방식). append-only trigger는 `trace_id`와 `operator`가 redaction 중에도 바뀌지 않도록 비교 항목에 넣었다.

## 기각한 대안

- 별도 `aip_audit_trace` 조인 테이블: 쓰기 문장이 늘고 원자성이 약해진다.
- trace id를 `request_key`에 합치기: 필터와 조인이 모호해지고 job의 `<run id>:<effect key>` 계약이 깨진다.
- 운영자 행의 actor를 가짜 principal로 채우기: 응용의 주체가 아닌 사람을 actor id로 표현하면 위임 감사(SEC-07)의 의미가 흐려진다.
- 운영자 이름을 인증된 값으로 취급: 환경 변수는 인증이 아니다. DB 역할을 함께 남겨 보완한다.

## 호환성과 보안

- 기존 정의, facts, digest는 바뀌지 않는다. 열이 없는 기존 테이블은 서버 시작(권한이 있을 때)이나 `provision`/adopt 재실행에서 올라가고, 옛 행은 `NULL`을 유지한다.
- 마이그레이션 권한이 없는 runtime role이 옛 테이블을 만나면 서버가 시작을 거부한다(상관관계가 조용히 사라지는 것보다 낫다). MySQL은 열이 없으면 감사 INSERT가 실패해 쓰기가 롤백된다(fail closed).
- trace id는 호출자가 보낸 `traceparent`에서 온다. 32자리 소문자 16진수이고 0이 아닌 값만 받으며 중복·형식 오류 헤더는 버린다. 감사 행에 호출자 문자열이 그대로 들어가지 않는다.
- 운영자 행의 `after`에는 개수·digest·scope 종류만 있다. 키, 비밀, 행 값은 없다.
- 한계: MySQL은 `rekey`와 `backfill`을 지원하지 않으므로 운영자 행이 없다. 감사 테이블이 아직 없는 배포에서 `rekey`/`backfill`은 기록 없이 실행되고 출력에 `audited:false`가 나온다(`rekey`). 운영자 이름은 선언이다.
