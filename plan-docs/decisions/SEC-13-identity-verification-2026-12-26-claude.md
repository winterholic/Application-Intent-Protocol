# SEC-13 본인 확인과 계정 수명주기 (K01) 설계 결정

상태: 구현됨(PostgreSQL). 결정 권한: 창시자 승인 2026-12-26(`sec-07-10-11-13-14-audit-secret-lifecycle-2026-12-26-claude.md` 권고 채택). 증거: `plan-docs/backend-capability/sec13-identity-verification-impl-2026-12-26-claude.md`.

## 문제

AIP는 인증된 principal(issuer/subject에 묶인 actor)까지만 안다. 이메일·전화 같은 연락처가 그 사람 것인지 확인하는 수단, 계정을 정지·종료하는 수명주기, 코드 추측·열거 공격에 대한 방어가 제품 경로에 없어 응용이 각자 만들어야 했다. 직접 만들면 코드가 평문으로 저장되거나, 틀린 시도 횟수가 롤백되거나, 응답 차이로 계정 존재가 새는 오류가 반복된다.

## 선택한 설계

서버 소유 테이블(인프라 schema, `aip service privacy enable`이 설치)과 인증된 세션 전용 route 3개.

- `POST /verify/start {purpose, target}`: 응답은 항상 같다(`accepted:true, expiresInSecs`). 코드를 새로 보냈든, 재전송 하한(`resend_floor_secs`) 안이라 보내지 않았든, 그 연락처가 이미 다른 계정에서 확인됐든 구별할 수 없다.
- `POST /verify/confirm {purpose, target, code}`: 틀린 코드, 잠긴 챌린지, 만료, 없음, 다른 purpose/target은 모두 같은 `WIRE.VERIFICATION_FAILED`다. 성공하면 챌린지를 소비하고, 연락처를 이 계정에 귀속하며, `PENDING` 계정을 `ACTIVE`로 올린다.
- `POST /verify/status`: 계정 상태와 확인된 purpose 목록.
- 코드는 `getrandom`에서 뽑은 N자리(6~9) 숫자이고 저장은 `sha256(챌린지 id, 세대, purpose, target, 코드)` digest다. 비교는 상수 시간이다. 챌린지는 (actor, purpose)당 하나이며 purpose와 target에 묶인다.
- 시도 횟수 정책: 틀린 시도는 별도 트랜잭션으로 커밋한다. 그래서 같은 요청에서 뒤이은 업무 트랜잭션이 롤백돼도 횟수는 남는다. 재전송은 세대(generation)를 올려 이전 코드를 무효로 하되 시도 횟수는 유지한다(재전송으로 추측 예산을 다시 채울 수 없다).
- 전달: 코드는 서버가 직접 보내지 않고 운영자가 둔 게이트웨이(https, 또는 loopback http)로 Standard Webhooks 서명 POST로 내보낸다. 전달 행은 `SENDING`을 HTTP 호출 전에 커밋하므로 호출 도중 죽으면 `UNKNOWN`이 되어 자동 재전송하지 않는다(중복 코드 발송 방지). 게이트웨이가 거절하면 `REFUSED` 후 재시도, 최종 실패는 `FAILED`다. 최종 상태가 되면 코드와 목적지를 지운다. 운영자는 `aip service privacy resolve-delivery --id N [--abandon]`으로 UNKNOWN을 재시도 또는 포기한다. 게이트웨이는 메시지 id로 중복을 걸러야 한다.
- 계정 수명주기: `PENDING -> ACTIVE <-> SUSPENDED -> CLOSED`. SUSPENDED와 CLOSED는 actor의 `aip_principals`를 비활성화하고 `min_iat`를 올려 살아 있는 세션을 끊는다. CLOSED는 되돌릴 수 없다. 모든 전이는 사유와 함께 `aip_account_events`에 남는다. 전이는 운영자 CLI(`aip service privacy account-state`)와 erase 엔진만 한다. 최종 사용자 route에는 상태를 바꾸는 호출이 없다.
- 모든 route는 위임(`x-aip-on-behalf-of`)을 `WIRE.FORBIDDEN`으로 거부한다. 계정은 자기 자신에 대해서만 행동한다.

## 대안과 기각 사유

1. 코드를 DSL/정책 조건으로 노출: 새 정책 의미를 만들고 fingerprint가 바뀐다. 기각(정책 술어는 후속, SEC-14 문서 참고).
2. 서버가 SMTP/SMS를 직접 호출: 실제 외부 계정과 비용, 비밀 관리가 서버 안으로 들어온다. 기각. 게이트웨이 계약만 정의한다.
3. 틀린 시도를 업무 트랜잭션 안에서 카운트: 롤백되면 무제한 추측이 된다. 기각.
4. 응답으로 "이미 사용 중"을 알림: 계정 열거. 기각.

## 호환성

기존 정의·facts·digest는 바뀌지 않는다. `privacy` 설정이 없으면 route는 모두 `WIRE.NOT_FOUND`처럼 동작하고(지원하지 않는 경로) 테이블도 필요 없다. 설정이 있는데 테이블이 없으면 서버가 시작을 거부한다(`aip service privacy enable` 안내). 새 wire 코드는 `WIRE.VERIFICATION_FAILED`뿐이며 `spec/wire-errors.md`에 등록됐다. 관리형 응답은 `contractFingerprint`를 싣는다.

## 보안 고려

- 열거: start/confirm 응답은 본문·상태 코드가 같다. 단, 지연 시간 차이(DB 쓰기 유무)는 측정하지 않았다(한계).
- 추측: purpose당 `max_attempts`(1~10)와 TTL(30초~24시간). 잠기면 올바른 코드도 거부.
- 저장: 코드 평문은 전달 행에만 있고 최종 상태에서 삭제. 챌린지에는 digest만 있다.
- 한계: 연락처가 한 번 계정에 귀속되면 다른 계정이 같은 연락처로 확인할 수 없다(재귀속·이전 절차는 운영자 수동, 이번 범위 밖). 게이트웨이 가용성과 도달성은 AIP가 보장하지 않는다. 비밀번호·MFA·소셜 로그인은 범위 밖이다. MySQL 배포에서는 `privacy` 설정을 서버가 거부한다(`PRIVACY_UNSUPPORTED`). MySQL의 기존 인증 challenge 저장소 계약은 그대로다.
