# EXEC-03: 확장 접근 범위(grant, 정책, 롤백) 계약 결정

상태: 새 문법·wire 없음. 기존 `access` grant와 `internal` 전이의 계약을 실행 증거로 고정했다. 승인: 창시자 2026-12-27(담당 에이전트가 결정).

## 문제

확장이 자원에 닿는 범위가 코드 경로마다 따로 검증되고 있었다. 증명이 없던 항목: `internal` 전이를 동기 쓰기 확장이 grant로 적용하는 경로, 호출자 정책(다른 행위자, 정지된 행위자) 유지, 확장이 나중에 실패할 때 앞서 적용한 효과의 롤백, 확장 안 페이지 읽기의 가시성.

## 확정한 계약

1. `internal` 전이는 호출자의 직접 `/apply`에서 `WIRE.NOT_EXPOSED`다. 그 전이를 `access`에 적은 쓰기 확장과 job만 적용한다. `access`에 없는 ctx 호출은 SQL 전에 `WIRE.ACCESS_NOT_DECLARED`다.
2. 확장의 ctx 읽기와 적용은 호출자의 정책을 그대로 따른다(`rows read when`, `allow`, 명명된 규칙). grant는 정책을 우회하지 않는다.
3. 동기 쓰기 확장은 한 transaction이다. 이후 예외, 업무 거절, worker 소멸, 보이지 않는 행에 대한 두 번째 적용 실패 모두 앞선 전이를 롤백한다. 멱등 재생은 같은 key 재요청이 두 번째 효과를 만들지 않는다.
4. durable job은 효과마다 커밋하고 journal 영수증을 남긴다. 이후 실패해도 커밋한 효과는 정확히 한 번 남고, 재시도는 영수증을 재생한다.
5. 확장 안 `ctx.data.read` 페이지는 호출자 자신의 행만 선언된 정렬로 돌려준다.

## 기각한 대안

- job도 한 transaction으로 묶기: 외부 효과(HTTP, 파일)와 합칠 수 없고 긴 job이 연결과 잠금을 오래 잡는다. 기존 효과 journal 모델을 유지한다.
- 확장에 정책 우회(서비스 권한) 옵션: 새 권한 모델이므로 이번 범위가 아니다.

## 호환성과 보안

동작 변경 없음. 실행 증거: PostgreSQL Node/Python(`exec03_extension_access.rs`), MySQL(`mysql_exec_contracts.rs`), Linux Bubblewrap CI.
