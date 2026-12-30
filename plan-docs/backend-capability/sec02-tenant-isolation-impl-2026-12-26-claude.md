# SEC-02 tenant 자동 격리 구현 증거

설계: `plan-docs/decisions/SEC-02-tenant-isolation-2026-12-26-claude.md`. 커밋: f5aacfc7(핵심), ac5f2724(확장·SDK·CLI 시험).

## 구현
- 운영자 선언 `tenancy`(service.json)가 resource별 tenant 컬럼을 지정하고, `aip service tenancy` 명령이 PostgreSQL RLS 정책을 만든다. 요청은 `x-aip-tenant` 헤더와 서명된 세션의 tenant 소속으로 확정되며 transaction마다 `aip.tenant`/`aip.actor` GUC를 설정한다. DB 정책이 마지막 방어선이라 planner 누락이 있어도 다른 tenant 행은 보이지 않는다.
- 새 DSL 문법 없음(운영자 선언 방식, SEC-14 선례). tenancy 없는 배포는 facts·digest가 같다.
- 거절: tenant 없는 요청과 소속이 아닌 tenant는 fail closed. tenant 바인딩된 durable job·event·file·object·message·rag·privacy는 `WIRE.TENANT_UNSUPPORTED`. MySQL은 지원하지 않음.

## 공격 시험 (`spikes/spike-v6-transport/tests/tenancy_http.rs`, PostgreSQL 실DB)
read, create, apply, bundle, compose, aggregate, job, extension, events에 대해 다른 tenant 대상 공격을 시험한다(파일 안의 각 시험 이름 참조). 결과: 마지막 전체 실행 21 passed.
`crates/aip-service/tests/tenancy_cli.rs`(1), `tenancy_mysql_refusal.rs`(1, mysql feature), SDK: `product/tests/sdk-tenant.test.ts`, `product/tests/python_sdk_tenant_test.py`.

## 한계
GUC는 raw SQL을 쓸 수 있는 DB 역할이 바꿀 수 있다(서비스 역할은 BYPASSRLS·소유자가 아니어야 함, `product/DATABASE-ROLES.md`). MySQL 미지원. 위 tenant 바인딩 거절 항목.
