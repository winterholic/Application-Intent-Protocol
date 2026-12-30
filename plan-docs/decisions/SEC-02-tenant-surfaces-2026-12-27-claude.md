# SEC-02 tenant 격리의 나머지 경로 설계 결정

상태: 구현됨(PostgreSQL 전 경로, MySQL은 어댑터가 제공하는 경로). 승인: 창시자 2026-12-27(권장 설계를 새 공개 계약으로 구현, 열린 선택은 담당 에이전트가 결정). 기반: `SEC-02-tenant-isolation-2026-12-26-claude.md`(PostgreSQL), `SEC-02-mysql-tenancy-2026-12-26-claude.md`(MySQL). 구현 증거: `plan-docs/backend-capability/ten2-gaps-2026-12-27-claude.md`.

## 문제

앞선 SEC-02는 읽기·쓰기·job·파일·event·메시지를 tenant에 묶었지만, tenant 경계 밖에서 실행될 경로는 조용히 열지 않고 `WIRE.TENANT_UNSUPPORTED`로 거절했다. 거절된 경로는 `/objects/*`, `/rag*`, 실시간 구독(WebSocket·socket.io), `/operation/stream`, `/privacy/*`, 파일 mount, 시간·webhook·outbox·message trigger였다. 다중 tenant 서비스는 이 경로 때문에 tenancy를 켤 수 없거나, 켜면 기능을 잃었다. 기준은 같다. 한 tenant의 데이터는 다른 tenant나 tenant 없는 요청에서 읽기·쓰기·목록·구독으로 닿지 않고, 구독 중에 membership이 폐기되면 끝나야 한다.

## 선택한 설계

1. 새 DSL 문법을 만들지 않는다(`docs/PRINCIPLES.md` §4, DD-04). 새 공개 계약은 `service.json`의 trigger `tenant` 항목, WebSocket·socket.io 인증의 `tenant`, wire code `WIRE.ERASE_TENANT_UNREACHABLE` 하나다.
2. 요청 범위 tenant 칸(`spike_v3_write::tenant_ctx`)을 모든 경로의 단일 근거로 쓴다. durable 저장소(job, 파일, event, 메시지, 객체, RAG 문서)는 스키마를 바꾸지 않고 owner 문자열 `<owner>|tenant=<id>|actor=<id>`로 tenant를 구분한다. 이전 SEC-02가 job·파일·event·메시지에 쓴 방식을 객체와 RAG에도 그대로 쓴다.
3. `x-aip-tenant`는 모든 경로에서 의도일 뿐이다. 서버가 활성 membership을 확인한 뒤에만 칸을 채우고, 없음·알 수 없음·폐기·타인은 같은 `WIRE.TENANT_FORBIDDEN`이다. raw `/objects/*` 경로도 인증 뒤에 같은 확인을 한다.
4. 오래 사는 경로는 도중에도 membership을 다시 묻는다(`recheck_tenant`). 이벤트·데이터 구독의 poll마다, stream의 `still_authorized`마다, 객체·RAG·privacy는 owner 검증(`validate_principal`)마다 확인한다. 폐기되면 `WIRE.TENANT_FORBIDDEN`과 함께 연결이 끝나고, 처리 중이던 RAG·객체 호출은 결과를 돌려주지 않는다. WebSocket은 인증 프레임 `{"type":"auth","token","tenant"}`, socket.io는 CONNECT 인증 `{token, tenant}`로 tenant를 정한다. 한 연결은 한 tenant에 묶인다.
5. trigger(schedule, webhook, outbox handler, message handler)는 설정 항목에 `tenant`를 쓴다. 실행마다 서비스 principal이 그 tenant의 활성 member인지 확인하고(`in_trigger_tenant`, PostgreSQL은 `tenant_is_member`, MySQL은 `Membership`), 맞으면 그 tenant의 칸 안에서 job을 수락한다. 아니면 실행하지 않고 행·메시지는 남긴다(실패 닫힘). 시작 검증은 닫힌 세계다. tenancy가 켜져 있으면 모든 trigger가 형식이 맞는 `tenant`를 가져야 하고, 꺼져 있으면 `tenant`를 쓴 trigger가 시작을 거절한다.
6. outbox 행은 그 행을 만든 원본 행(`source`, `source_id`)이 handler의 fence 안에서 보이는지로 handler에 나눈다(`outbox_visibility`). 원본이 scoped resource가 아니면 tenant 데이터가 아니므로 모든 handler에 보인다. outbox 고유 키는 `(topic, tenant)`이고 메시지 범위 tuple에 tenant가 들어간다. 같은 topic·queue를 여러 tenant가 처리하려면 tenant마다 항목을 둔다.
7. `/privacy/*`는 계정 단위 요청이다. 내보내기는 계정이 활성 member인 tenant마다 scoped resource를 같은 연결에서 fence를 넣고 빼며 읽어 `export.tenants.<id>.<name>`에 담고, 읽을 수 없던 tenant는 `unreachableTenants`에 적는다. `/privacy/export/get`은 조회 시점에 membership이 남은 tenant만 돌려준다. 삭제는 tenant마다 target(`tenant:<id>:resource:<R>`, `tenant:<id>:jobs|files|objects`)을 따로 만들고, 계정이 더는 member가 아닌 tenant의 target은 지운 것으로 세지 않고 `WIRE.ERASE_TENANT_UNREACHABLE`로 FAILED 처리한다. 사용자의 데이터가 남았는데 삭제됐다고 보고하는 쪽이 더 나쁘다.
8. 파일 mount는 관리 파일이 tenant owner에 속하므로 별도 코드 없이 다른 tenant에서 `WIRE.NOT_FOUND`다. 막던 거절만 제거했다.
9. MySQL은 어댑터가 제공하는 경로(jobs, 파일, events read/head, 메시지, 네 종류의 trigger)만 tenant에 묶는다. 객체·RAG·privacy·파일 mount·정적 mount·실시간·`/operation/stream`은 MySQL 배포가 설정에서 이미 거절하거나 어댑터 거절(`WIRE.ADAPTER_UNSUPPORTED` 등)을 돌려주며, tenancy와 무관하게 같은 코드다. `WIRE.TENANT_UNSUPPORTED`는 tenancy 선언이 없는 서버에 헤더를 보낸 경우로 좁혔다(wire code 설명 갱신).
10. MySQL UUID tenant: 같은 시험에서 MySQL 8.4가 fence view의 membership `EXISTS (SELECT 1 ... WHERE CAST(org_id AS CHAR) COLLATE utf8mb4_bin = aip_tenant() ...)`에 대해, 색인 순서상 첫 tenant가 아닌 UUID tenant에서 멤버가 있는데도 빈 결과를 돌려주는 것을 확인했다(`semijoin=off` 또는 리터럴·세션 변수 비교에서는 정상, 정수 tenant에서는 재현되지 않음). 실패는 숨김 방향이라 유출은 아니지만 UUID tenant가 쓸 수 없다. UUID tenant에서는 membership 검사를 행 생성자 `IN`으로 바꿨다. `(aip_actor(), aip_tenant()) IN (SELECT CAST(actor) , CAST(tenant) FROM membership WHERE active <> 0)`는 같은 의미이고 모든 시험 조합에서 정확했다. 정수 tenant의 `EXISTS`는 그대로 둔다.

## 기각한 대안

- 경로마다 tenant 코드를 따로 넣기: owner 문자열 하나로 구분되는 저장소에 같은 규칙을 한 곳(칸)에서 적용하는 편이 빠뜨릴 곳이 적다.
- trigger를 tenancy와 함께 계속 거절하기: 시간·webhook·outbox가 필요한 다중 tenant 응용이 tenancy를 못 쓰게 된다. trigger마다 tenant를 명시하게 하고 membership을 매번 확인해 서비스 principal 권한 확대를 막았다.
- trigger가 모든 tenant를 순회하기: 어느 tenant의 권한으로 실행됐는지 흐려지고 membership 확인이 모호하다.
- privacy 요청을 활성 tenant 하나로 제한: 계정의 데이터가 다른 tenant에 남아도 삭제 완료로 보고된다. 계정 단위로 tenant별 target을 나누고 닿지 못한 것을 실패로 말하는 쪽을 택했다.
- MySQL에 객체·RAG·privacy를 새로 구현: 이번 범위가 아니다. 어댑터 거절을 문서화하고 시험으로 고정했다.
- MySQL UUID에서 `semijoin=off` 세션 설정: 연결 수명과 요청 경로마다 보장해야 하고, view 정의가 서버 설정에 의존하게 된다.

## 호환성

`tenancy` 설정이 없으면 요청·SQL·wire 동작이 이전과 같다. 이전에 `WIRE.TENANT_UNSUPPORTED`를 돌려주던 경로는 이제 동작한다(거절 응답에 의존하던 클라이언트는 없다고 확인되지 않았으므로 확인 필요). tenancy가 켜진 서버에서 trigger를 쓰려면 설정에 `tenant`를 추가해야 시작한다(이전에는 trigger 자체가 시작 거절이었으므로 기존 배포는 깨지지 않는다). 새 wire code는 `WIRE.ERASE_TENANT_UNREACHABLE` 하나이고 `spec/wire-errors.md`를 재생성했다. durable 저장소 스키마는 바뀌지 않는다. tenancy를 켜기 전에 만든 행·객체는 tenant 없는 요청에서만 보인다. MySQL 정수 tenant의 view는 바뀌지 않고, UUID tenant 배포의 view만 새 정의로 다시 만들어야 한다. 서버 시작이 설치된 view와 선언의 seal을 비교하므로 `aip service tenancy enable`을 다시 실행해야 하는지는 확인 필요(이번 시험은 view를 새로 만드는 경로만 실행했다).

## 보안 고려

- 모든 경로의 tenant는 서버가 membership을 확인한 값이며, 헤더·인증 프레임의 값을 그대로 쓰지 않는다. 형식이 틀린 값은 쿼리에 닿기 전에 `WIRE.BAD_REQUEST`다.
- 구독·stream·진행 중 호출은 membership 폐기 뒤 다음 poll 또는 응답 직전에 끝난다. 폐기 뒤에는 이미 열린 연결이 새 행을 받지 못한다.
- trigger의 서비스 principal은 tenant마다 membership을 가져야 하고, 폐기되면 그 tenant에서만 멈춘다. 다른 tenant의 같은 principal 실행에는 영향이 없다.
- 한계: PostgreSQL의 GUC 우회(SQL을 직접 실행할 수 있는 역할)와 MySQL 직접 SQL은 이전 SEC-02와 같은 전제다. socket.io의 watch 프레임은 PostgreSQL에서 `WIRE.ADAPTER_UNSUPPORTED`이므로 PostgreSQL에서는 CONNECT의 tenant 결속만 시험할 수 있다.
