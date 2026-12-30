# SEC-09 저장 암호화: 서빙 경로 연결 설계

상태: 구현됨(PostgreSQL). 승인: 창시자 2026-12-26(권고 설계를 새 공개 계약으로 구현해도 됨, 열린 선택은 담당 에이전트가 결정). 앞선 결정: `SEC-09-encryption-activation-2026-12-26-claude.md`(이 문서가 그 1~4를 구현으로 닫는다). 증거: `plan-docs/backend-capability/sec09-served-2026-12-27-claude.md`.

## 문제

암호화 필드의 조각(봉인기, 열기, DEK 저장소, 암호화 journal, rekey 엔진, 백업·삭제)은 라이브러리 계층에서만 검증돼 있었고, `aip service`는 init·migrate는 `BAD_FACTS`, serve는 `DEF.ENCRYPTION_RUNTIME_UNAVAILABLE`로 닫혀 있었다. 조각을 한 경계로 연결하지 않은 채 일부만 열면 평문이 새는 경로(감사, 멱등 기록, 읽기 결과, worker 쓰기)가 생긴다.

## 선택한 설계

1. **경계 객체 하나.** `aip_execution::EncryptionBoundary`(스키마, KEK provider, 연결 팩토리, blind index 키)를 만들어 `Infrastructure.encryption`으로 주입한다. 전송 계층은 이 경계가 없거나 관계형 어댑터(MySQL)면 암호화 사실이 있는 정의의 listen을 `Unsupported`로 거절한다. 라이브러리 수준의 `require_supported_runtime`은 그대로 두고(많은 시험이 의존), 서비스가 키·설정 검사를 마친 뒤에만 `aip_migrate::allow_encrypted_facts()`로 migrate의 사실 울타리를 연다.
2. **쓰기.** 봉인된 쓰기 경로는 id를 서버가 정한다(uuid 또는 `nextval`). 호출자가 준 `id`, `*__bidx`, 프레임 모양(`v2:`)의 텍스트는 다음처럼 다룬다: id와 index 컬럼은 `WIRE.FIELD_NOT_EXPOSED`, `v2:` 텍스트는 검증을 다시 거친 일반 값으로 봉인. 봉인기가 없으면 평문은 `WIRE.ENCRYPTION_UNAVAILABLE`로 거절한다. ref scope는 대상 행의 존재를 확인한 뒤 별도 연결에서 scope DEK를 커밋하고, 셀은 같은 transaction에서 봉인한다.
3. **검색.** `lookup: eq` 필드에 한해 blind index: HMAC-SHA-256 tag `bidx_v1:{keyid}:{b64url}`를 `<col>__bidx` 컬럼에 저장하고, 질의 값을 같은 정규화(NFC, Email 소문자, Decimal 정규화)와 같은 함수로 계산해 비교한다. tag는 (schema, resource, field)에 묶인다. 키는 KEK에서 HKDF로 파생하며(`aip.bidx.root.v1`) `encryption_index: {key, next?}`로 활성 KEK와 독립 선택한다. `unique`는 tag 위에서 성립한다. 정렬·범위·집계·`like`는 지원하지 않으며 정의 시점에 `DEF.ENCRYPTED_FILTER_FORBIDDEN` 등으로 거절하고 호출 시점에도 `WIRE.ENCRYPTED_FIELD_NOT_QUERYABLE`로 막는다.
4. **읽기.** 계획이 만든 행·필드 정책 결과를 id 인코딩 후에 연다(`finish_opened`). 열기는 정책 뒤에 오며, 다른 scope로 옮겨 붙인 프레임과 같은 scope의 다른 행으로 옮긴 프레임은 `WIRE.ENCRYPTION_CORRUPTED`(또는 scope 불일치는 UNAVAILABLE)로 열리지 않는다.
5. **감사·멱등.** 감사 스냅샷은 암호화 필드에 대해 `$encrypted` 표지와 키 버전만 남긴다. 멱등 지문과 효과 journal은 지문 키로 계산해 평문을 담지 않는다.
6. **키 회전.** `aip service rekey --options`가 서빙 중 실행한다: `sweep`(기본), `promote`(새 DEK 세대를 epoch 확인과 함께 만든 뒤 sweep), `rewrap`(활성·읽기 가능 DEK의 봉투 KEK를 활성 KEK로), `reindex`(`__bidx_next` 채움), `flip`(`LOCK TABLE`로 `__bidx_next`를 `__bidx`로 교체, 비어 있으면 거절). KEK는 `k2,k1` 형식의 ring으로 회전하며 KEK 값은 SEC-10 Vault 매핑을 먼저 보고 없으면 환경 변수에서 읽는다(Vault가 설정되면 환경 대체 없음).
7. **시작 검사.** serve·init·migrate는 DB 연결 전에 설정과 키 출처를 검사하고, 시작 직전에 저장된 데이터 키를 실제로 열어 보는 readiness probe로 틀린 KEK 값을 `ENCRYPTION_KEY_MISMATCH`로 닫는다. 코드: `ENCRYPTION_CONFIG_REQUIRED`, `ENCRYPTION_INDEX_KEY_REQUIRED`, `ENCRYPTION_INDEX_KEY_UNKNOWN`, `ENCRYPTION_KEY_UNAVAILABLE`, `ENCRYPTION_KEY_MISSING`, `ENCRYPTION_KEY_MISMATCH`, `ENCRYPTION_OWNER_SCOPE_UNSUPPORTED`, `ENCRYPTION_ADAPTER_UNSUPPORTED`, `ENCRYPTION_READINESS_FAILED`, `INVALID_ENCRYPTION_CONFIG`.
8. **MySQL.** 암호화 정의를 서빙하려 하면 시작 시 `ENCRYPTION_ADAPTER_UNSUPPORTED`로 거절하고 DB를 바꾸지 않는다.

새 DSL 문법은 추가하지 않았다. `encrypted(scope, lookup)`는 기존 선언이므로 5개 작성 형식과 golden은 바뀌지 않는다. 새 공개 표면은 `service.json`의 `encryption_index`, `rekey` 옵션의 `action`, 위의 서비스 코드다.

## 기각한 대안

- 결정적 암호화(AES-SIV)로 검색: 암호문이 곧 index가 되어 키 회전이 전체 재암호화가 되고 값 동등 관계가 드러난다.
- index 키를 활성 KEK에 묶기: KEK 회전마다 전체 reindex가 필요하다. 독립 설정으로 분리했다.
- 읽기만 또는 쓰기만 먼저 열기: 감사·멱등·worker 경로로 평문이 새는 중간 상태가 생긴다.
- 호출자 id 허용: 프레임이 (resource, field, id)에 묶여 있으므로 호출자가 id를 정하면 프레임 재사용 공격 면이 넓어진다. 서버 id로 고정했다.
- owner scope: 소유자 행이 바뀌는 의미(키를 누구에게 묶는지)가 정해지지 않아 `ENCRYPTION_OWNER_SCOPE_UNSUPPORTED`로 닫아 둔다.

## 호환성

- 암호화 선언이 없는 배포는 영향이 없다(경계가 만들어지지 않고, 새 컬럼도 없다).
- 암호화 정의를 가진 배포의 init·migrate·serve는 이전에는 거절됐고 이제는 설정이 있으면 수락한다. 설정이 없으면 이전과 같은 방식으로(DB를 바꾸지 않고) 거절하되 코드가 `ENCRYPTION_CONFIG_REQUIRED`로 구체화됐다.
- init 직후 deployment schema 구조 기록과의 일치를 지키기 위해 암호화 provisioning은 RT-05 quarantine 테이블(deployment schema 안에 생기는 유일한 인프라 객체)을 만들지 않는다(`provision_infrastructure_with(.., false)`). 별도 `provision` 명령의 동작은 그대로다.

## 보안

- 저장소에는 프레임과 tag만 있다(시험: 행 JSON, 감사, 멱등 journal, `pg_dump` 산출물에서 평문 부재 확인).
- 키 없는 복원본은 시작하지 않는다(`ENCRYPTION_CONFIG_REQUIRED`, `_KEY_MISMATCH`, `_KEY_MISSING`).
- blind index가 드러내는 정보: 같은 값은 같은 tag를 가진다(빈도 분석 가능). 이 때문에 `lookup: eq`는 선언한 필드에서만 켜지고 tag는 (schema, resource, field)별로 달라 필드 간 비교는 안 된다.
- Vault가 설정되면 KEK는 설정 파일과 프로세스 환경에 없다. provider에 닿지 못하면 시작이 거절된다.

## 한계(문서화한 잔여)

- 이중 기록(`next`) 구간에서 한쪽 키만 보는 롤링 재시작이 섞이면 그 사이의 유일성은 보장하지 않는다. `flip`은 쓰기를 멈춘 뒤 실행하고 `key`를 바꿔 재시작한다.
- index가 가리키는 KEK는 키 출처에 남아 있어야 한다.
- RETIRED 데이터 키는 rewrap하지 않는다.
- durable job과 worker 쓰기 확장의 평문 쓰기는 봉인기를 거치지 않으므로 거절된다.
- 클라우드 KMS 어댑터, owner scope, 평문↔암호화 컬럼 전환, 외부 채택 DB는 범위 밖이다.
