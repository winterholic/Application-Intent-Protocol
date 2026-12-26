# SEC-10 secret 실행 중 갱신(hot reload) 설계 결정

상태: 구현됨. 승인: 창시자 2026-12-26(권장 설계를 새 계약으로 구현). 구현 증거: `plan-docs/backend-capability/secmy-gaps-2026-12-27-claude.md`. 선행 결정: `SEC-10-secret-provider-2026-12-26-claude.md`(6번 "실행 중 갱신 없음"을 이 결정이 선택 기능으로 대체한다).

## 문제

provider 값은 시작 때 한 번 읽어 `Resolved`에 두고, 이미 만든 객체(연동 broker, DB 풀, metrics token)는 그 값을 복사해 쥔다. 회전하려면 재시작이 필요했다. 재시작 없는 회전이 필요하지만 두 가지를 깨면 안 된다. 하나는 값 두 개가 섞이는 순간이고, 다른 하나는 provider 장애 때 옛 값으로 무한히 운영하는 것이다.

## 선택한 설계

1. 새 설정 `secrets.refresh = {interval_seconds: 1..3600, max_stale_seconds: interval..86400}`. 없으면 이전과 동작이 같다(재시작 회전). 알 수 없는 키는 거부하고 유예(max_stale)는 반드시 명시한다.
2. 갱신은 `serve`에서만 돈다. 한 번 실행하고 끝나는 명령은 한 번만 해석한다. 매 주기마다 매핑 전체를 다시 읽고, **모든 이름이 성공했을 때만** 집합 전체를 한 번에 교체한다(일부만 바뀐 상태를 만들지 않는다). provider 호출은 `interval+5초`로 끊는다. 부트스트랩 token도 매 주기 다시 읽으므로 `token_file` 회전도 반영된다.
3. 실패(연결 불가, 거부, 삭제, 형식 오류)한 갱신은 마지막 정상 값을 유지한다. 단 마지막 **성공** 시각부터 `max_stale_seconds`가 지나면 매핑된 모든 이름은 값이 없다(`var`가 오류). 환경 변수로 대체하지 않는다(시작 때와 같은 fail closed). 다음 성공 갱신이 자동으로 복구한다. 유예 안에서도 한 번의 오류가 요청을 막지 않는다.
4. 값을 사용 시점에 읽는 소비자만 바뀐다. 이름이 provider 매핑에 있고 갱신이 켜진 경우에만 라이브 소스를 연결하므로, 갱신을 켜지 않은 배포의 코드 경로는 그대로다.

   | 소비자 | 회전 반영 | 값이 없을 때 |
   | --- | --- | --- |
   | 연동 `secret_header_env`, `secret_query_env`(고정·스트림 endpoint) | 다음 요청 | 요청을 보내지 않음(`NotSent`, 확정 미전송) |
   | 연동 `oauth2.client_secret_env` | 다음 토큰 요청(이미 받은 토큰은 만료까지) | 토큰 요청 안 함(`TokenUnavailable`) |
   | `metrics.token_env` | 다음 요청 | 401(고정값으로 대체하지 않음) |
   | PostgreSQL URL(`database_url_env`) | 이후 새로 여는 풀 연결(열린 연결은 유휴 시간 60초로 순환) | 새 연결 실패(`Connect`), 열린 연결은 계속 |

   재시작이 필요한 것(문서에 명시): 수신·발신 webhook 서명 secret(이미 `previous_*` 겹침 회전 절차가 있고 제공자와의 합의가 필요), trigger 비밀, `oauth2.client_id_env`, 사용자 OAuth 설정, RAG/model provider 키, broker 접속 정보, 객체 저장소 자격, MySQL 접속 URL, adapter env, privacy/objects CLI. 이들은 시작 때 값을 복사해 쥔다.
5. 연동 fingerprint는 시작 때 값으로 계산한 채 유지한다. 회전이 endpoint의 의미를 바꾸지 않기 때문이다.
6. 값은 계속 프로세스 메모리에만 있고 환경에 쓰지 않는다. `secrets check`는 `hot_reload` 설정만 추가로 보여 주며 값과 경로는 출력하지 않는다.

## 기각한 대안

- 소비자 객체를 매번 재구성(broker·풀 교체): 진행 중 호출과 breaker·DNS 고정 상태 이전 계약이 필요하고, 값이 섞이는 순간이 생김. 사용 시점 읽기가 더 작고 안전하다.
- 실패 시 즉시 닫기: 일시적 provider 장애가 전체 장애가 된다. 유예를 두되 상한을 둔다.
- 유예 무제한 또는 기본값: 장애·삭제된 secret이 옛 credential로 조용히 운영되는 것을 허용한다. 그래서 유예를 필수 명시, 상한 24시간.
- 갱신 기본 켬: 기존 배포의 동작을 바꾼다. 선택 기능으로 둔다.

## 호환성

`secrets.refresh`가 없으면 동작·출력이 같다. 새 설정 키만 추가한다. 새 오류 코드와 wire 변경은 없다. 정의 언어와 fingerprint는 바뀌지 않는다.

## 보안

값·경로·token은 어디에도 출력하지 않는다. 유예가 끝나면 닫힌다(환경 변수로 열리지 않는다). 부분 갱신이 없다. 갱신 작업은 `serve`에서만 있고 provider 호출은 시간 상한이 있다.

## 한계

- 유예 안에서 provider에서 삭제·회수한 secret은 최대 `max_stale_seconds`까지 옛 값으로 쓰인다(운영자가 유예 길이로 선택).
- DB URL 회전은 새 연결에만 적용된다. 이미 열린 연결은 순환될 때까지 옛 credential로 이어진다. 옛 credential은 DB 쪽에서 회수해야 즉시 끊긴다.
- 표의 재시작 필요 항목.
