# SEC-09 저장 암호화: 활성화, 검색, 키 회전 결정

상태: 결정 기록. 구현 상태는 "서빙 경로 닫힘 유지"(아래 1). 승인: 창시자 2026-12-26(새 계약 승인, 열린 선택은 담당 에이전트가 결정). 증거: `plan-docs/backend-capability/secgap-gaps-2026-12-27-claude.md`.

## 현재 사실

- 암호화 필드의 선언, 셀 봉인(sealer)과 열기(opener), DEK 저장소, 암호화된 멱등 journal, durable rekey, 논리 백업·복원, 논리 삭제는 각각 라이브러리 계층에서 실제 PostgreSQL로 검증돼 있다(이번 세션에 다시 실행: 아래 증거 파일).
- 제품 listener는 이 조각이 한 경계로 연결될 때까지 닫혀 있다. `init`/`migrate`는 `BAD_FACTS`, `serve`는 `DEF.ENCRYPTION_RUNTIME_UNAVAILABLE`, 운영 rekey는 inventory 증명 없이는 닫힌다. 이번에 이 거절을 실제 명령으로 고정하는 시험(`encryption_gate_matrix`)을 추가했고, 거절이 DB 구조를 바꾸지 않음을 확인한다.

## 결정

1. **활성화**: 이번 범위에서 서빙 경로를 열지 않는다. 열려면 다음이 한 번에 연결돼야 한다: (a) `init`/`migrate`가 암호화 컬럼(셀 text)과 DEK·scope metadata를 만들고, (b) `serve`가 `encryption` 설정으로 KEK provider와 DEK 저장소를 열어 sealer·opener를 쓰기·읽기 planner 양쪽에 연결하고, (c) 멱등 journal·감사 기록이 암호화 필드를 평문으로 남기지 않고, (d) 읽기 결과 열기가 행·필드 정책 뒤에 오며, (e) rekey가 inventory 증명 위에서 열리고, (f) 외부 DB 채택·MySQL은 계속 거절한다. 일부만 열면 "열린 것처럼 보이는데 어떤 경로는 평문"인 상태가 가장 위험하다. 게이트는 그 상태를 구조적으로 막는 유일한 장치이므로 한 번에 연결하고 한 번에 연다. 이번 작업은 그 연결 전에 지원 범위를 사실대로 고정했다.
2. **검색**: 암호화 값에 대한 지원 연산은 **동등(eq)뿐**이며 `lookup: eq` 선언 필드에 한한다. 방식은 blind index다: scope의 키에서 파생한 HMAC-SHA-256을 정규화한 값에 적용해 별도 컬럼에 저장하고, 질의 값을 같은 방식으로 계산해 비교한다. 정규화는 타입별 단일 규칙이다(Text NFC, Email 소문자, Decimal 정규화). 값을 쓰는 경로와 찾는 경로가 같은 함수를 쓴다. blind index는 같은 값이 같은 index를 갖는다는 정보를 드러내므로 `unique`는 허용하되 빈도 분석이 가능함을 문서화한다. 정렬·범위·접두·전문·집계·like는 지원하지 않으며 `WIRE.ENCRYPTED_FIELD_NOT_QUERYABLE`로 거절한다(현재 동작 유지). index 키는 DEK 회전과 독립된 버전을 갖고 회전은 이중 쓰기 뒤 재색인으로 한다.
3. **키 회전**: KEK 교체는 DEK 재봉투(rewrap)로 빠르게, DEK 교체는 durable rekey(재개 가능, 사용량 예약과 writer epoch 확인)로 한다. 둘 다 기존 엔진을 쓰며 운영 명령은 inventory 증명(선언된 모든 암호화 컬럼이 inventory에 있음)을 요구한다. 현재 `aip service rekey`가 이 증명 없이는 닫히는 것을 유지한다.
4. **지원하지 않는 조합**(거절을 시험으로 고정, `product/OPERATIONS.md` 표): 암호화 정의의 init·migrate·serve, 평문↔암호화 전환, 외부 채택 DB와 MySQL(범위 밖이며 이를 고정하는 별도 시험은 없음), 암호화 값 필터·정렬·집계, 증명 없는 운영 rekey, KMS provider.

## 기각한 대안

- 일부 경로만 먼저 활성화(예: 쓰기만): 위 1의 위험.
- 결정적 암호화(AES-SIV 등)로 동등 검색: 암호문 자체가 index가 되어 키 회전이 전체 재암호화이고, 값 길이와 동등 관계가 암호문에서 곧바로 드러난다. HMAC index는 키를 분리해 회전할 수 있다.
- 평문 컬럼에 `valueCiphertext: Text`로 우회: 암호화 지원으로 세지 않는다(설계 13 §0.1).

## 한계와 다음 단계

이 문서는 활성화의 구현이 아니다. SEC-09 수용 기준 중 "서빙 경로의 암호화 필드 CRUD·검색·재키"는 미충족이며, 위 1의 (a)~(f)를 하나의 변경으로 연결하는 작업이 남았다. 첫 단계는 (a)와 (b)를 시험 가능한 최소 단위(`Text` 단일 resource, scope service)로 연결하는 것이다.
