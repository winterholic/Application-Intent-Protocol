# AIP facts migration

2026-10-05 구현 전 검토: `docs/PRINCIPLES.md` §4의 설계 관문 8개와 `plan-docs/decisions/DD-12-schema-evolution.md`를 대조했다. 이 크레이트는 prototype의 V1 execution facts와 `spike-v2-read::sqlgen::create_ddl_in`을 사용한다. root의 옛 Core IR 진화 코드를 제품 facts에 억지로 연결하지 않는다.

1. 원칙 1·2·4·6: 앱별 수동 DDL을 줄이고, 정의와 서버의 최종 통제를 유지한다. 잠금과 배포 절차가 늘어나는 긴장은 있다.
2. 호출자의 read/apply 표현 범위는 바꾸지 않는다. 배포 정의의 변경만 판정한다.
3. 개발자는 같은 정의와 필요한 경우 정형 backfill/convert만 쓴다. 새 서버 endpoint는 요구하지 않는다.
4. 클라이언트는 DDL·승인권을 갖지 않는다. 배포 운영자가 plans digest를 확인해 apply에 전달하며, 서버는 DB 상태와 계획을 잠금 안에서 재확인한다.
5. 다섯 작성 형식의 결과인 동일 execution facts를 받으므로 JS/TS·Python 작성 경로를 바꾸지 않는다.
6. 정본은 facts 한 개다. 계획·저널·생성 DDL은 파생물이다. migration 지시의 알 수 없는 키는 거부한다.
7. typed diff와 journal은 데이터 보존·권한 변경 검토에 필요한 내부 수단이다. 새 DSL이나 별도 Core IR을 요구하지 않는다.
8. PostgreSQL 범위(OI-DB1)와 구버전 클라이언트 공존(OI-P2)은 미결정이다. 현재 구현이 이를 영구 정책으로 정하지 않는다.

현재 API는 `init`, `plan`, `apply`, `preflight`이며 모두 `Result<serde_json::Value, serde_json::Value>`를 반환한다. `init`은 새 전용 schema만 만들고, `plan`은 읽기 전용 snapshot에서 변경과 digest를 산출한다. `apply`는 그 digest와 일치할 때만 advisory lock과 관리 테이블 잠금 안에서 DDL, metadata, journal을 한 트랜잭션으로 기록한다. 적용 후 같은 트랜잭션에서 소유 shadow schema에 새 정의를 fresh 생성해 실제 catalog와 비교한다. `preflight`는 정의·저널·실제 catalog 지문을 확인한다.

`migration` 인자는 `{"backfill":[{"resource":"Member","field":"score","value":7}],"convert":[{"resource":"Member","field":"score","to":"Int?"}]}` 형태다. SQL 본문은 받지 않는다. `backfill` 값은 대상 필드의 JSON scalar 타입이어야 하며, `convert`는 대상 타입과 정확히 일치해야 한다. 구조·타입·범위·enum·unique 변경은 PostgreSQL 검증에 실패하면 전체 트랜잭션이 취소된다. `Destructive`·`SecurityReview` 결과는 plan digest 확인을 요구한다. `Blocked`/`Unsupported`는 적용을 거부한다.

`aip_principals`의 `(issuer,subject)`와 `actor_id` 결합은 트리거가 재배정을 막는다. `enabled`와 `min_iat`는 철회 목적으로 갱신할 수 있다. 실제 catalog 지문에는 관리 schema의 함수 본문도 포함된다. 커밋 응답이 불명확할 때 같은 계획 digest를 다시 적용하면 최신 journal·facts·catalog를 대조하고 이미 반영된 경우 `alreadyApplied`를 반환한다.

배포 설정의 ID wire는 facts 바깥의 영속 설정이다. 제품 CLI의 `init_with_wire`와 prototype 이관 `apply_with_wire`는 metadata·wire·저널을 한 트랜잭션으로 저장한다. wire를 선택하지 않는 라이브러리 `init`/`adopt::apply`는 `runtime_wire=NULL`을 허용하며, 이 경우 운영 기동 전 `bind_wire(db_url,schema,"safe"|"decimal")`이 현재 정의·catalog를 잠금 안에서 검사한 뒤 한 번 고정한다. 이미 고정된 값과 다른 wire는 거부한다. 최초 고정 시 기존 멱등성 principal은 실제 전송 계층의 `actor:<id>:ids:safe-number-v13` 또는 `actor:<id>:ids:decimal-string-v13`, 같은 모드의 `anonymous:ids:<label>` 형식과 요청 wire가 일치해야 한다. 다른 wire나 알 수 없는 principal이 한 건이라도 있으면 고정을 거부해 미확정 쓰기의 다른 key 재시도를 막는다. `bind_wire` 호출은 metadata 데이터만 갱신하고 DDL이나 facts digest를 바꾸지 않는다.

상수 `backfill`은 `ADD COLUMN ... DEFAULT <상수>`(PostgreSQL 11 이상)로 적용한 뒤 기본값을 제거한다. 행을 갱신하거나 테이블을 다시 쓰지 않으므로 잠금 시간이 행 수와 무관하다. 합성 데이터 1200만 행에서 이전 방식(ADD→UPDATE→SET NOT NULL)은 20초 statement 한도에서 취소됐고 그동안 읽기가 약 20초 막혔다. 현재 방식은 적용 0.8초, 점 조회 최대 대기 0.76초였다(로컬 PostgreSQL 17, 좁은 테이블, 측정 코드 `tests/large_backfill.rs`). 적용은 한 트랜잭션이라 중간에 끊기면 전부 취소되고 같은 plan digest로 다시 적용할 수 있다. 잠금을 못 얻으면 2초 뒤 `DB_LOCK`으로 실패한다. 상수가 아닌 변환(`convert`)은 테이블을 다시 쓴다. 1200만 행 Text→Int 변환은 4.5초였고 20초 한도를 넘는 크기에서는 안전하게 취소되며 배치 변환은 제공하지 않는다.

현재 제약: 일반적인 애플리케이션 정책 호환성 증명, 권한 확대의 수학적 판정, 한도를 넘는 대형 테이블의 배치 변환, 구버전 클라이언트 공존, 임의 데이터 변환, 자동 역방향 rollback은 제공하지 않는다. PostgreSQL의 `lock_timeout`과 전체 작업 기한이 적용된다. 운영 DB 연결 권한은 별도 배포 계정으로 제한해야 하며, 이 크레이트의 plan digest는 인증 주체 확인을 대신하지 않는다.

이 라이브러리의 facts 인자는 V1 sema가 산출한 execution facts를 전제로 한다. 직접 만든 JSON을 받는 공개 API에는 식별자·enum 값·비교 연산자·`exists` 대상 등의 최소 검사를 두었지만, 임의 정책 AST의 의미와 모든 표현식을 독립적으로 검증하지는 않는다. 제품 CLI는 사용자 정의를 sema로 분석한 결과만 전달해야 한다.

목표 구조 검증은 임시 schema의 catalog에서 물리 열 순서를 제외하고 schema 이름을 치환한 뒤 실제 schema와 비교한다. 이 이름 치환은 SQL 파서가 아닌 catalog 문자열 치환이므로, schema 이름이 SQL 문자열 리터럴이나 함수 본문에 등장하는 특수 정의는 의미가 같아도 검증이 실패할 수 있다. 임시 schema 이름이 facts와 겹치면 적용을 거부한다. 검증 실패는 전체 트랜잭션을 취소하며, 임시 schema 이름은 소유를 확인한 트랜잭션 안에서만 삭제한다.

## 제한된 운영자용 nullable Int 청크 backfill (OPS-03 v1)

기존 단일 트랜잭션 `migrate`와 별개인 청크 경로다. 이미 확장된 소유 PostgreSQL schema의 nullable `Int?` 필드, 명시적 자기 bigint PK, 정수 값과 1–1000행 상한만 받는다. UUID/shared PK, 외부 schema, 범위·기본값·복합 제약·RLS·트리거·정책/불변식 의존이 있는 대상은 보수적으로 거부한다. 임의 SQL, 데이터 변환, 일반 배치 변환이나 구버전 AIP 클라이언트 공존은 지원 범위에 포함하지 않는다.

`backfill-plan`은 읽기 전용이며 현재 컴파일 facts, DDL/structure/runtime-wire marker, 최신 migration journal 및 DB/schema/owner/물리 table identity, typed 값, 상한과 별도 progress schema의 정확한 DDL을 digest에 묶는다. `phase=provision`의 `backfill-start --apply <provision-digest>`만 해당 DDL을 실행하고 아직 job은 만들지 않는다. 별도의 읽기 전용 `phase=execution` 계획은 실제 schema/table/index OID와 PostgreSQL이 생성한 UUID generation을 묶은 새 digest를 반환하며 `backfill-start --apply <execution-digest>`가 job을 만든다. 존재하는 임의 schema를 채택하거나 자동 수리하지 않는다. progress schema 분실·재생성은 새로운 generation이므로 이전 execution digest/key를 재사용할 수 없다. 이전 영수증은 원본 복구 없이는 추론하지 않는다. 별도 schema에는 소유자 전용 binding/job/receipt 테이블만 있으며 binding과 실제 OID, catalog 및 ACL을 대조한다. 관리 schema의 생성/비교/marker/저널은 그대로 유지한다. 운영 DB 소유자는 이미 신뢰 경계에 있으므로 digest는 인증을 대신하지 않는다.

각 `backfill-step`은 기존 migration lock의 shared 모드로 진행 중 migration을 배제하고, 해당 job row를 `FOR UPDATE`로 직렬화하며 대상 테이블의 `SHARE UPDATE EXCLUSIVE` 잠금을 사용한다. 일반 AIP 요청의 shared lock 및 PostgreSQL의 일반 DML row-exclusives는 호환된다. 임의 DDL 운영자는 기존과 같이 같은 migration advisory lock을 준수해야 한다. NULL인 행만 PK 순서로 `FOR UPDATE SKIP LOCKED LIMIT` 후 정형 bound value로 갱신한다. 행 갱신·누적 카운터·step key의 요청 digest/결과가 한 트랜잭션에 저장된다. 최대 2초 lock/5초 statement/15초 step 기한이다. 큰 테이블에서 남은 NULL 탐색이 길어지면 실패할 수 있고 장시간 성능/일반 배치 변환은 별도 검증 대상이다.

같은 step key와 동일 행 상한은 이미 커밋된 정확한 영수증만 재생하며 다른 상한은 거부한다. `backfill-status`에서 현재 정의를 제시하면 과거 phase의 영수증도 소유자로 조회할 수 있다. 이전 phase의 동일 키 영수증만 읽기 재생할 수 있으며 새 키는 거부한다. 커밋 미확정/timeout은 같은 키로 조회/재시도하며 새 키를 임의로 발행하지 않는다. 누적 행 수는 decimal string, `remainingNullsObserved`는 짧은 배치의 당시 NULL 존재 관측(가득 찬 배치에서는 null)이다. `completionCertified:false`는 항상 유지된다. 잠긴 행·늦은 NULL 쓰기를 다시 탐색하고 기존 별도 `migrate` 검토/적용으로 NOT NULL을 검증해야 한다. 기존 AIP fingerprint fence는 변경하지 않는다.

## 외부 schema와 UUID

`external::{introspect,plan_external,adopt_external}`은 원본 테이블을 소유하지 않는다. 실제 타입/nullable/PK/FK/기본값과 매핑을 확인하고, AIP schema의 security-invoker view와 metadata만 만든다. 원본 snapshot drift를 자동 재기준화하지 않으며 explicit plan이 필요하다. 같은 매핑의 정책 업데이트·같은 최신 plan 재조회는 신원/멱등 기록을 보존한다. 외부 marker에는 일반 owned DDL migration을 허용하지 않는다. UUID 종류 변경은 identity/FK 이관 의미가 없어 Unsupported다. [설계·범위](../../plan-docs/uuid-adoption/DESIGN.md)를 참고한다.
