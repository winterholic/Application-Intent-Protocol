# AIP 제품 서비스 통합

2026-10-05 사용자 지시에 따라 운영 인증·일반 마이그레이션·제품 통합을 구현 범위에 포함한다. 기존 실험의 미구현 경계가 새 작업을 제한하지 않는다.

## 구현 전 설계 관문

1. 원칙 1·2·3·4·6을 실현한다. 운영 설정·배포 절차가 늘지만 화면마다 endpoint와 DTO를 작성하지 않는다.
2. 호출자의 공개 필드 선택 read와 direct apply 범위를 유지한다. 배포나 인증 설정은 호출자 권한을 늘리지 않는다.
3. 앱별 서버 구현은 기존 하나의 정의와 선택적 확장으로 유지한다. 인증 제공자와 DB 배포는 제품 공통 기능이다.
4. API access-token의 서명·용도·수명·발급자·대상을 검증하고 DB actor 매핑을 매 요청 확인한다. 권한·비용·값·트랜잭션은 기존 실행 엔진에서 최종 검사한다.
5. 다섯 정의 형식과 Node/Python 확장, 같은 TypeScript SDK를 재사용한다. 새로운 언어별 서버 엔진을 만들지 않는다.
6. 제품 `aip service`는 검증된 caller 계약 정본을 쓴다. 기존 root 명령의 PoC Core IR은 호환 도구로 유지하며 새 서비스의 계약으로 혼합하지 않는다.
7. V1·V2·V3·V4·V5·V6 코드를 제품 경로에 재사용한다. 설정·신원 연결·배포 저널만 공통 조립층으로 추가한다.
8. 이번 구현은 최종 라이선스·Id wire·독립 DSL 채택·구버전 계약 공존을 영구 결정하지 않는다. 외부 IdP를 교체 가능한 운영 설정으로 선택한다.

## 운영 경계

HTTP listener는 loopback에서 TLS reverse proxy 뒤에 둔다. 제품은 개발 토큰 발급이나 actor 헤더 우회를 제공하지 않는다. DB는 로컬 또는 인증서와 호스트를 검증하는 TLS 연결을 사용한다. 토큰·DB URL·JWKS 키를 로그에 출력하지 않는다. 같은 프로세스의 서비스는 한 schema만 사용한다.

마이그레이션은 owned schema에서 테스트한다. 실행 전 plan으로 SQL·변경 분류·데이터 영향을 확인하고 plan digest로 적용 대상을 고정한다. 일반 변환의 미지원 형태는 임의 SQL로 추측하지 않고 구체 오류로 거부한다.

서비스 기동 때 정본 정의와 실제 schema를 preflight로 확인한다. 실행 중인 서비스는 각 `/read`·`/apply`·`/status`·`/extension`·`/operation`·`/capabilities` 작업 전 작업용 DB 연결에서 배포 shared advisory lock을 잡고 `aip_migrate_meta.facts_digest`를 기동 시 정의와 다시 비교한다. 이 잠금은 결과가 준비될 때까지 유지된다. 마이그레이션의 exclusive 잠금과 직렬화되므로 진행 중인 작업을 마친 뒤 새 배포가 적용되고, 이전 정의를 든 listener의 후속 요청은 `WIRE.DEPLOYMENT_CHANGED`로 거부된다. DB 잠금·marker 조회 실패는 실행 없이 거부한다. `/session`은 정책 데이터를 실행하지 않아 이 배포 잠금을 잡지 않는다. 이 요청별 비교는 기동 시 catalog preflight를 대체하지 않으며, 외부의 임의 DDL 변경을 매 요청 검출한다는 보장은 아니다.

## 실행과 재검증

설정 예제와 초기화·사용자 연결·SDK 생성·변경 배포·prototype 이관 순서는 [제품 실행 절차](../../product/OPERATIONS.md)를 따른다. 실제 운영의 JWT 제공자와 TLS reverse proxy는 배포 환경에서 구성한다.

정의 변경 뒤 새 binding과 새 정의로 서버를 재시작한다.

일반·부분 수정은 공개 전이의 `patch` 필드 목록과 `expect` 조건으로 선언한다. 기존 `/apply`·배포 fence·transaction을 공유한다. `service gen --lang python`은 같은 계약 지문의 Python TypedDict와 apply helper를 생성하며 기본은 기존 TypeScript다. [수정 선언과 호출](../../product/GENERAL-UPDATE.md)을 따른다.

`principal revoke`는 연결을 비활성화하고 폐기 시각까지 발급한 JWT를 제외한다. 같은 actor 재활성화가 과거 토큰을 되살리지 않는다. 없는 신원의 폐기는 성공으로 보고하지 않는다. 현재 root CLI의 제품 테스트는 JWT 권한·재기동·live 정책 migration·폐기·원본 보존·설정 음성 대조와 실제 기존 서버의 멱등 결과 이관을 포함한다.

## resource 독립 실행 후속

현재 제품은 top-level `operation read`와 업무 resource가 없는 `actor principal` 모드를 지원한다. 같은 형식·SDK·Node/Python worker를 사용하며 별도 컨트롤러를 요구하지 않는다. 운영 PostgreSQL·인증·배포 fence는 유지한다. 실제 문법과 지원 범위는 [동기 operation](../../product/EXECUTION.md), 현재 durable 실행은 [관리형 실행](../../product/MANAGED-EXECUTION.md), 파일 hosting·실시간·스토리지·메시징·Linux 설정은 [서버 인프라](../../product/INFRASTRUCTURE.md)를 따른다. 이전 [Job 제안](../../plan-docs/backend-capability/durable-job-proposal.md)은 설계 이력이다.

## UUID와 외부 PostgreSQL

`id: Uuid`는 두 wire에서 UUID 문자열로 왕복한다. `service gen --lang python`도 리소스별 UUID Id 타입을 생성한다. 기존 DB는 `introspect`로 deny-all 정의/매핑 초안을 만들고 `external_mapping` 설정과 `adopt-external`로 채택한다. 업무 schema에 DDL하지 않으며 별도 AIP schema의 view와 metadata를 사용한다. 동일 매핑의 정책 재배포는 metadata만 갱신한다. [명령·권한·제약](../../plan-docs/uuid-adoption/DESIGN.md)을 따른다.

### 운영 job 조회의 판정 경계

`aip service jobs list`의 `unsettledEffects`는 페이지에 속한 job을 한 번에 조회한다. `redrivable`은 보존된 FAILED 입력·grant 외에 현재 배포 digest와 미확정 효과 부재도 확인한 조회 시점의 판정이다. 이후 상태가 바뀔 수 있으므로 `jobs retry`의 잠금과 재검사를 대체하지 않는다. 조회 실패는 `JOBS_FAILED`, 변경 명령의 불확정 결과는 `JOBS_UNSETTLED`로 구분한다. MySQL 8.4에서도 같은 목록과 판정 계약을 제공한다. `aip service jobs compensation list|show|resume|waive`(PostgreSQL 전용, `compensation_cli.rs`)는 실패한 workflow의 멈춘 보상을 다루며, 조회 실패는 `COMPENSATION_COMMAND_FAILED`, 쓰기의 불확정 결과는 `COMPENSATION_UNSETTLED`다. 자세한 동작은 `product/OPERATIONS.md`. MariaDB 서비스 운영 명령 지원까지 의미하지 않는다.
