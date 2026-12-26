# SEC-07 후속: 위임 대상과 행 소유 확인 설계 결정

상태: 구현됨(PostgreSQL). 승인: 창시자 2026-12-26. 원 결정: `SEC-07-delegated-access-2026-12-26-claude.md`. 증거: `plan-docs/backend-capability/sec-followups-2026-12-26-claude.md`.

## 선택

원 결정의 계약(grantee의 정책이 데이터 범위의 전부이고 대상은 감사 귀속과 기한에만 쓰임)을 **기본값으로 유지**하고, 운영자가 켜는 **행 소유 결속**을 추가했다.

- `aip service delegation owner --resource R --operation O --field F`가 `aip_delegation_owner(resource, operation, owner_field)`에 한 행을 넣는다. `O`는 전이 이름 또는 `$create`다. 검증: 배포 facts에 resource와 operation이 있고, `F`가 actor resource를 가리키는 참조이거나 actor resource 자신의 `id`여야 한다. 그 밖(Text, Bool, 다른 resource 참조, 없는 필드, 식별자 아닌 값)은 `BAD_DELEGATION`.
- 위임된 쓰기(`x-aip-on-behalf-of` 있음)가 결속된 operation에 닿으면 쓰기 transaction이 전이 판정 전에 선택된 모든 행의 `F`가 대상 본인인지 확인한다(`require_owned_rows`). 하나라도 아니거나 행이 없으면 같은 `WIRE.FORBIDDEN`("위임 권한 없음")이고 아무것도 바뀌지 않는다. 판정 전에 확인하므로 다른 사람의 행 상태(이미 닫힘 등)가 오류로 새지 않는다. 일괄 요청은 전부 아니면 전혀 아니다.
- `$create`는 소유 필드 값이 요청에 리터럴로 있고 대상 본인이어야 한다(`require_owned_values`). 누락·다른 사람·표현식은 거절이다.
- 위임 없는 요청은 영향이 없다. 서버는 요청마다 표를 읽고, 표가 없던 시기에 시작한 서버는 결속을 무시한다(`owner: None`, 그 서버는 새 표를 보려면 재시작).
- 확장과 job의 안쪽 쓰기는 같은 쓰기 코드를 지나므로 같이 적용된다.

## 기각·한계

- 정의 언어에 소유 선언을 넣는 안: 모든 작성 형식과 fingerprint 변경이 필요하고 결속은 배포마다 운영자가 정하는 성격이라 기각.
- 읽기(`$read`)는 결속하지 않는다. 읽기 범위는 grantee의 행 정책이 정한다. 읽기 계획기를 바꾸는 일이라 이번 범위에서 하지 않았다(문서화된 한계).
- 소유 판정은 선언한 단일 필드의 동등 비교다. 다단계 관계(팀 소속 등)는 표현하지 못한다.
- 대상은 actor resource의 id로 해석되어야 한다. 불투명 문자열 대상은 결속된 operation에서 항상 거절된다.
