# SEC-02 자동 tenant 격리 설계 결정

상태: 구현됨(PostgreSQL). 승인: 창시자 2026-12-26(새 계약 승인, 열린 선택은 담당 에이전트가 결정). 구현 증거: `plan-docs/backend-capability/sec02-tenant-isolation-impl-2026-12-26-claude.md`.

## 문제

정의의 정책(`rows read when ...`, `allow ...`)은 resource마다 응용이 쓴다. 다중 tenant 응용에서 정책 하나를 빠뜨리면 다른 tenant의 행이 읽히거나 쓰인다. 수용 기준은 read, create, apply, bundle, compose, aggregate, job, extension, events 경로의 cross-tenant 공격 시험이다. 정책을 믿지 않고 경계를 엔진이 강제해야 한다.

## 선택한 설계

1. 새 DSL 문법을 만들지 않는다. `docs/PRINCIPLES.md` §4와 DD-04에 따라 새 문법은 다섯 작성 형식·golden·planner 전체를 건드린다. SEC-07(`delegation owner`)과 SEC-14(`privacy`)가 같은 이유로 고른 방식을 따라 `service.json`의 `tenancy` 선언과 `aip service tenancy enable|status|disable`로 한다. 정의 fingerprint와 기존 앱의 facts·digest는 변하지 않는다.
2. 경계는 PostgreSQL RLS다. scoped 테이블마다 `ENABLE`+`FORCE ROW LEVEL SECURITY`, 허용 정책 `aip_tenant_base USING(true)`와 제한 정책 `aip_tenant_fence FOR ALL`. 제한 정책은 (a) owner 컬럼 = 세션의 활성 tenant, (b) 활성 membership 존재(행위자·tenant·active)를 USING에, 그리고 WITH CHECK에는 scoped끼리의 모든 Ref가 같은 fence 아래에서 보이는 행을 가리킬 것을 더한다. 제한 정책은 AND로 합쳐지므로 응용 정책이 `true`여도 fence가 남는다.
3. owner 컬럼은 불변이다(`aip_tenant_owner_<resource>` trigger, SQLSTATE 42501). 행을 다른 tenant로 옮기는 갱신은 정책이 아니라 trigger가 막는다.
4. 활성 tenant는 요청 헤더 `x-aip-tenant`다. 헤더는 의도이고 서버가 인증된 행위자의 활성 membership을 확인한 뒤에만 연결에 `aip.tenant`·`aip.actor`를 세션 GUC로 설정한다(연결 풀이 대여 시 설정, 반납 시 `DISCARD ALL`). 없음·알 수 없음·폐기·타인은 한 가지 `WIRE.TENANT_FORBIDDEN`이다. 헤더 없음은 활성 tenant 없음이며 scoped 행이 없다(fail closed). tenant 없는 서버에 헤더는 `WIRE.TENANT_UNSUPPORTED`.
5. 멱등 receipt 키에 tenant를 붙여(`principal_key`) 한 tenant의 응답이 다른 tenant로 재생되지 않는다.
6. 시작 검증: 역할이 `rolsuper`·`rolbypassrls`이거나, fence가 없거나, 정책 본문 지문(`pg_get_expr`)이 설치 당시 주석과 다르면 시작을 거부한다.
7. tenant 경계 밖에서 실행될 경로는 조용히 열지 않고 `WIRE.TENANT_UNSUPPORTED`로 거절한다. `/jobs/*`, `/files/*`, `/objects/*`, `/messages/*`, `/rag*`, `/events/*`, `/operation/stream`, `/verify/*`, `/privacy/*`, socket.io, 파일 mount. 시작 시에는 관계형 adapter, privacy, trigger, Mongo/Redis와의 조합을 거절한다. worker extension(`ctx.data.read/apply`)은 같은 연결 풀을 쓰므로 fence 안에서 실행된다.
8. 선언 검증(`enable`/시작)은 닫힌 세계다. 모든 resource가 scoped 또는 global 하나, scoped는 root를 가리키는 Ref owner 정확히 하나, membership 필드 타입과 `unique actor,tenant`, global→scoped 참조 금지, 외부 저장소 금지. membership 자체의 create가 `allow true`이거나 `active`를 뒤집는 전이면 거절한다.

## 기각한 대안

- 정의 언어에 `tenant` 선언 추가: 다섯 작성 형식·golden·MySQL planner·fingerprint를 함께 바꿔야 하고 기존 앱 digest가 변한다. 운영자 선언으로 같은 강제를 얻는다.
- 응용 계층에서 SQL에 `WHERE tenant=` 주입: planner 경로 하나(예: worker callback, aggregate 하위조회)를 놓치면 새어 나간다. DB 정책은 모든 문장에 적용된다.
- tenant별 schema/DB: 연결 풀·migration·digest가 tenant 수만큼 늘고 공유 reference 데이터를 못 쓴다.
- 서버가 owner 필드를 채움: create 계약(`values`에 owner 포함)을 바꾸게 된다. 지금은 호출자가 값을 주고 fence가 활성 tenant와 같은지만 검사한다.

## 호환성

`tenancy` 설정이 없으면 요청·SQL·wire 동작이 이전과 같다. 새 wire code는 `WIRE.TENANT_FORBIDDEN`(Az/Never), `WIRE.TENANT_UNSUPPORTED`(Rq/Never) 둘이고 `spec/wire-errors.md`가 재생성됐다. 새 SDK 옵션은 선택이다(TypeScript `withTenant`, Python `tenant=`).

## 보안 평가와 남은 한계

- 막는 것: 응용 정책 누락, 다른 tenant 행 읽기·쓰기·이동·참조, 폐기된 membership(다음 문장부터), 재생을 통한 교차 응답, fence가 풀린 DB로의 시작.
- 막지 못하는 것(정직한 한계): runtime 역할로 임의 SQL을 실행할 수 있는 공격자는 `aip.tenant`를 바꿀 수 있다(위협 모델은 응용 경로의 버그와 cross-tenant 요청). 업무 `unique`가 tenant를 포함하지 않으면 tenant 간 값 충돌이 존재 여부를 드러낼 수 있다. membership 관리 정책은 응용 책임이다.
- 미지원(요청 단계에서 거절, 후속): tenant 바인딩된 durable job·events·files·objects·messages·rag·privacy, MySQL.
