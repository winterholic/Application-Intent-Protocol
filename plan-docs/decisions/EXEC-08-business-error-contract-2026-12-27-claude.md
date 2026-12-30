# EXEC-08: 업무 오류 계약(거절, 확장 결함, worker 소멸, 인프라) 결정

상태: 계약 고정과 증거 구현. job의 업무 사유 노출은 이 문서 시점에는 도입하지 않았고, 같은 날 후속 결정 [EXEC-08-job-rejection-status-2026-12-27-claude.md](EXEC-08-job-rejection-status-2026-12-27-claude.md)로 도입했다(아래 "도입하지 않은 것" 절은 그 결정으로 대체됨). 승인: 창시자 2026-12-27(담당 에이전트가 결정).

## 문제

`ctx.reject`는 동기 쓰기 확장에서만 문서에 있었고, 읽기 operation과 job의 결과, 그리고 업무 거절·확장 결함·worker 소멸·인프라 장애가 호출자에게 서로 구분되는지에 대한 증명이 없었다. 문서는 읽기와 job에서 `EXTENSION_ERROR`로 끝난다고 적어 실제(레지스트리의 `WIRE.EXTENSION_REJECTED`)와 달랐다.

## 확정한 계약

| 부류 | code | retry | job |
| --- | --- | --- | --- |
| 업무 거절 | `WIRE.EXTENSION_REJECTED` (+`appCode`,`msg`, 동기) | never | 즉시 FAILED |
| 확장 결함 | `WIRE.EXTENSION_ERROR` | never | 즉시 FAILED |
| worker 소멸 | `WIRE.WORKER_FAILED` | later | 시도 한도까지 재시도 |
| 인프라 | `WIRE.DB_UNAVAILABLE` | later | 한 시도만 소모하고 재시도 |

모든 부류에서 응답과 job 결과에는 개인 표식(예외 문장), 경로, 스택이 없다. 동기 응답은 `requestId`로 서버 로그의 같은 코드를 찾는다. PostgreSQL job은 시도마다 `job_attempt_finished` 한 줄(run id, 시도, 상태, 플랫폼 코드)을 남긴다(MySQL의 `mysql_job_attempt_finished`와 같은 모양). 입력·출력·메시지는 로그에 없다.

## 도입하지 않은 것: job의 `appCode`/`msg` 전달

필요 조건은 `aip_jobs`(PostgreSQL)와 MySQL `aip_jobs`에 업무 사유 저장 열을 추가하는 스키마 변경(PG 업그레이드 단계, MySQL DDL, adopt 재실행)이다. 현재 `aip_jobs.error`는 플랫폼 코드 텍스트이고 settle 경로 전체(`Result<Value,&'static str>`)가 이를 전제한다. `error` 열에 접미사로 인코딩하는 대안은 코드 필터와 기존 소비자를 깨뜨린다. 업무 문장을 job 호출자(보통 비동기 소비자)에게 노출하는 것은 개인정보와 승인 범위 문제이기도 해서, 새 열을 정하는 별도 스키마 결정으로 남긴다. 현재 계약은 job에서 `FAILED`와 `WIRE.EXTENSION_REJECTED`로 업무 거절을 구분하게 하고, 사유는 job 입력과 결과 모델(성공 출력에 거절 사유를 담는 방식)로 표현하도록 안내한다.

## 호환성과 보안

새 wire 코드 없음. 새 로그 줄 하나(PostgreSQL job)만 추가. 거절 문구는 호출자 화면에 보일 수 있으므로 비밀을 넣지 않는다는 기존 지침 유지. MySQL 어댑터는 동기 읽기 operation을 아직 지원하지 않아 `/operation`이 `WIRE.ADAPTER_UNSUPPORTED`다(별도 항목).
