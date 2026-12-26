# EXEC-01: 확장 ABI 선언과 호환 정책 설계 결정

상태: 구현됨(PostgreSQL, MySQL은 같은 worker와 host 판정을 공유). 승인: 창시자 2026-12-27(권장 설계를 새 공개 계약으로 구현 승인, 열린 선택은 담당 에이전트가 결정). 증거: `plan-docs/backend-capability/execgap-gaps-2026-12-27-claude.md`.

## 문제

worker 프로토콜은 JSON 줄 frame이지만 확장 모듈이 어느 `ctx` 버전을 기대하는지 선언할 방법이 없었다. worker를 바꾸면 기존 확장이 조용히 다르게 동작하거나, 새 확장이 옛 worker에서 이름 없는 `undefined` 오류로 죽는다. 두 경우 모두 호출자는 원인을 알 수 없다.

## 선택한 설계

- 확장 모듈이 정수 ABI를 선언한다. Node `export const aipAbi = 1`, Python `AIP_ABI = 1`. 선언이 없으면 ABI 1(기존 확장 호환).
- worker는 지원 범위(현재 1)를 알고, 범위 밖 선언이면 **함수 실행 전에** 거부한다. 거부는 새 wire 코드 `WIRE.EXTENSION_ABI_UNSUPPORTED`(retry never, 고정 메시지, 모듈·값·원인 비노출)다.
- worker가 보낸 ABI 거부 frame은 host가 한 곳(`abi_refusal`)에서 검증한다. 확장 코드가 같은 코드를 위조해 던져도 일반 `WIRE.EXTENSION_ERROR`로 처리한다.
- `ctx.abi`로 확장이 현재 ABI를 읽을 수 있다. 타입 선언(`ctx.d.ts`, `aip_ctx.py`)에 반영했다.
- 호환 정책: 같은 번호 안에서는 추가만 한다. 의미 변경이나 제거는 번호를 올린다.

## 기각한 대안

- manifest 파일(`extension.json`)에 ABI를 두기: 파일이 하나 늘고 구현 digest·다섯 작성 형식·golden에 영향. 모듈 안 선언이 같은 digest 경로에 이미 포함된다.
- 정의 언어(`.aip`)에 `abi` 키워드 추가: 확장 언어가 아닌 정의 계약(fingerprint, 파서, 다섯 작성 형식)을 바꾸므로 비용이 크고 얻는 것이 없다. ABI는 worker와 확장 사이의 약속이다.
- 선언 없는 확장을 거부: 기존 확장을 모두 깨뜨린다.

## 호환성과 보안

선언 없는 확장과 `1`을 선언한 확장은 이전과 같다. worker 소스가 구현 digest에 들어가므로 업그레이드 시 수락된 durable job은 한 번 `WIRE.IMPLEMENTATION_CHANGED`로 끝난다(기존 정책, 문서에 명시). 선언 값은 신뢰하지 않는 입력이라 안전한 정수 1..=지원 범위만 받고 bool·실수·문자열·null은 거부한다. 거부 응답에 값이 없어 모듈 내용이 새지 않는다. 새 wire 코드 하나가 `spec/wire-errors.md`에 추가되었다(생성 파일).
