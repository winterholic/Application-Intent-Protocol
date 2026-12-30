# EXEC-08 잔여: job status의 업무 거절 사유(`run.rejection`)

상태: 구현과 검증 완료(PostgreSQL, MySQL 8.4, TypeScript, Python). 승인: 창시자 2026-12-26 일괄 위임(담당 에이전트가 결정). 앞선 [EXEC-08 업무 오류 계약](EXEC-08-business-error-contract-2026-12-27-claude.md)이 "별도 스키마 결정으로 남김"이라 한 부분을 이 문서가 닫는다.

## 문제

`ctx.reject(code, message)`로 끝난 durable job은 `FAILED`와 `WIRE.EXTENSION_REJECTED`만 보였다. 동기 호출자는 `appCode`와 `msg`를 받는데 job 호출자는 왜 거절됐는지 알 수 없어, 사유를 출력 모델로 우회하게 만들었다.

## 확정한 설계

- 저장: `aip_jobs.reject_code`, `aip_jobs.reject_message`(둘 다 nullable). PostgreSQL은 `text`, MySQL은 `VARCHAR(64) ascii_bin`과 `VARCHAR(256) utf8mb4_bin`. `error` 열은 그대로 플랫폼 코드만 담는다.
- 기록: worker가 `WIRE.EXTENSION_REJECTED`로 끝나고 `appCode`·`message`가 동기 거절과 같은 한도(`valid_app_code`: 대문자·숫자·`_`, 대문자로 시작, 48바이트 이하; `valid_reject_message`: 공백만이 아닌 1~200자, 제어·비가시 서식 문자 없음)를 통과했을 때만, 같은 settle 트랜잭션의 `fail_rejected`가 `state='FAILED'`, `error`와 함께 쓴다. 한도 밖의 `ctx.reject`는 기존대로 `WIRE.EXTENSION_ERROR`이고 사유가 없다. settle이 코드를 바꾼 경우(대기 중 effect로 `WIRE.EFFECT_UNKNOWN`, 권한 회수, 배포 변경, 취소)에는 `fail`만 쓰므로 사유가 남지 않는다.
- 노출: `/jobs/status`, `/jobs/cancel`, enqueue 재생의 `run.rejection = {"appCode","message"}`. `error == "WIRE.EXTENSION_REJECTED"`인 행에서만, `result_expires_at` 안에서만 읽고, 읽을 때 한도를 다시 검사한다(손상·수기 편집 값은 버림). `project_unsettled_run`은 사유를 지운다. 소유자 필터는 기존 status와 같다.
- 수명: payload 만료(`expire_payloads`)와 operator redrive가 두 열을 지운다. 만료 전에도 보관 기간이 끝나면 읽기에서 숨긴다.
- 개인정보/보안: 문장은 작성자가 호출자에게 보이도록 쓴 값이라는 기존 지침이 그대로다. 예외 문장, 스택, 경로, worker 출력은 이 경로로 올라가지 않는다(`job_rejection`이 `WIRE.EXTENSION_REJECTED`와 검증된 태그만 통과시킨다). 서버 로그의 `job_attempt_finished`에는 여전히 코드만 있다.
- SDK: TypeScript `JobReceipt.rejection?: JobRejection`, Python `run["rejection"]`과 생성 모듈의 `JobRejection` TypedDict. 두 SDK 모두 받은 값을 서버와 같은 한도로 다시 검사하고, `FAILED`+`WIRE.EXTENSION_REJECTED`가 아닌 run에 붙은 사유나 한도 밖 값은 `CLIENT.PROTOCOL_ERROR`로 거부한다(OPS-06 wire parity 시나리오 `jobs-rejection`).

## 대안

- `error` 열에 접미사 인코딩: 코드 필터와 기존 소비자를 깨뜨려 기각.
- 별도 테이블: 조인과 수명 관리가 늘고 settle 한 문장의 원자성이 사라져 기각.
- 사유를 `output`에 저장: `output`은 성공 결과의 계약(`/jobs/result`)이라 의미가 섞여 기각.

## 호환성

- 새 wire 필드는 추가형이다. 사유가 없는 run의 응답은 바이트 단위로 그대로다(`skip_serializing_if`). 새 wire 코드 없음.
- PostgreSQL: `aip_jobs` DDL이 바뀌어 새 deployment의 DDL digest가 달라진다. `aip-migrate`의 이전 형식 판별이 (공유 PK 이전) x (reject 열 이전) x (trace 열 이전)의 정확한 조합을 가려내 `aip service migrate`가 빠진 열만 `ADD COLUMN IF NOT EXISTS`로 더한다. 모르는 digest는 이전처럼 drift로 거부한다. 서버는 업그레이드 전 schema에서 기동을 거부하고 `aip service migrate`를 안내한다(기존 동작).
- MySQL: 메타 테이블은 `CREATE TABLE IF NOT EXISTS`라 기존 테이블에 열이 없다. 재채택(`adopt-external`의 `install_additive`, 새 배포는 `create_meta_tables`)이 `information_schema`로 열을 확인해 `ALTER TABLE ... ADD COLUMN`을 한 번씩 실행한다(MySQL 8.4에는 `IF NOT EXISTS`가 없음). 재실행해도 변화 없음. 재채택하지 않은 MySQL은 settle 문장이 새 열 이름 때문에 실패해 run이 settle되지 않는다(닫힌 방향의 실패). 운영 안내는 `adopt-external --apply` 재실행이다.

## 남은 한계

- 중첩 job의 자식 거절은 부모 journal에 코드만 남는다(기존 계약). 자식 run 자체의 status에는 사유가 있다.
- MariaDB 대상 CI 증거는 이번에 만들지 않았다(코드는 `information_schema` 방식이라 같은 경로).
