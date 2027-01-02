# 내장 계정 provider (PostgreSQL)

`service.json`에 `accounts` 섹션을 넣으면 서비스가 직접 가입, 로그인, refresh 세션, 메일 인증, 비밀번호 재설정, API key를 처리한다. 앱은 비밀번호 해시, refresh 토큰 저장, JWT 서명, 세션 폐기 코드를 쓰지 않는다. 외부 IdP를 쓰는 배포는 이 섹션 없이 그대로 동작하고, 같은 서비스에서 둘을 함께 쓸 수도 있다.

이 문서는 실제로 구현하고 검증한 범위만 적는다. 지원하지 않는 것은 마지막 절에 따로 적었다.

## 지원 범위

| 항목 | 상태 |
|---|---|
| PostgreSQL 배포 (`database_adapter` 생략 또는 `postgres`) | 지원. MySQL/MariaDB 배포에서 `accounts`를 쓰면 `ACCOUNTS_UNSUPPORTED`로 거부한다. 그쪽의 비밀번호 로그인은 기존 `credentials` 설정이고, 이 섹션은 그 설정을 읽지도 바꾸지도 않는다 |
| managed principal(`actor`)과 resource actor(`actor Member`) | 지원. 숫자 id와 uuid id 모두 |
| external storage 배포 | 지원하지 않음. 서비스가 actor 행을 만들 수 없어 시작할 때 `ACCOUNTS_UNSUPPORTED`로 거부한다 |
| 토큰 세션(`session.mode: "token"`, 기본) | 지원: RS256 `at+jwt` access token(900초 이하) + HttpOnly refresh 쿠키 |
| 서버 세션 쿠키(`session.mode: "cookie"`, 명시적 선택) | 지원: 불투명 HttpOnly 쿠키 하나가 서비스 요청을 직접 인증한다. access token 없음. 아래 "서버 세션 쿠키 모드" |

## 동작

계정은 actor 행과 `aip_principals` 바인딩(`issuer = auth.issuer`, `subject = 계정 id`)으로 만들어진다. 요청이 들어오면 외부 IdP 토큰과 같은 경로(`aip_auth::AuthenticatorImpl`)가 principal을 찾아 actor로 실행한다. 그래서 정책(`rows read when owner = actor`)은 계정이 만든 토큰에도 똑같이 적용되고, 호출자가 actor, role, tenant를 본문이나 헤더로 고를 방법이 없다. `signup`은 허용 키 밖의 필드(`role`, `actor`, `user_id` 등)를 422로 거부한다.

토큰은 `auth.issuer`와 `auth.audience`를 그대로 쓰고 `sid`(로그인 세션 id) 클레임을 더한다. 서명 공개키는 `auth.jwks`에 있어야 하고, 시작할 때 서명한 확인용 토큰이 검증을 통과하지 못하면 서비스가 시작하지 않는다.

내장 세션인지 외부 토큰인지는 **서명이 검증된 토큰 헤더의 `kid`가 `accounts.kid`와 같은가**로 정한다. `sid` 클레임으로 정하지 않는다(Keycloak, Okta, Auth0, Entra 같은 표준 OIDC 공급자도 `sid`를 보낸다). `accounts.kid` 키로 서명한 토큰은 살아 있는 로그인 세션을 가리키는 `sid`가 있어야 하고(없으면 거부), 다른 `kid`의 토큰은 `sid`가 있든 없든 기존 외부 JWT 경로 그대로이며 auto-provisioning도 그대로다. 그래서 `accounts.kid`는 `auth.jwks`에 있는 외부 IdP 키의 `kid`와 겹치면 안 된다. 겹치는 배포는 지원하지 않는다.

### 저장소

새 테이블은 배포 스키마가 아니라 AIP 관리 인프라 스키마(`aip_infra_*`)에만 생긴다: `aip_accounts`, `aip_auth_sessions`, `aip_auth_refresh_tokens`, `aip_auth_challenges`, `aip_api_keys`. `accounts`가 없으면 아무것도 만들지 않는다. 앱 테이블, 정의 digest, 공개 카탈로그, 생성 산출물은 바뀌지 않는다. 설치는 `aip service provision --config ...`(migration 역할)이고, 서버 시작 때도 같은 DDL을 시도하며 권한이 없으면 이미 설치된 테이블을 받아들인다.

### 비밀번호

argon2id(19 MiB, t=2, p=1, 계정마다 임의 salt). 로그인은 없는 주소, 비활성 계정, 잠긴 계정, 틀린 비밀번호를 같은 401(`WIRE.UNAUTHENTICATED` / `invalid_credentials`)과 같은 계산량으로 답한다. 옛 해시의 파라미터가 지금 값보다 약하면 로그인 성공 때 다시 해시한다. 연속 실패 `login_lockout.max_failures`(기본 10)회면 `lock_secs`(기본 300초) 동안 잠기고, 잠금도 같은 답이다.

### refresh 세션

- refresh 토큰은 1회용이다. 쓰면 다음 토큰이 나오고(쿠키 교체), 이미 쓴 토큰을 다시 내면 그 로그인 세션 전체가 폐기된다(`refresh_token_reused`). 그 세션의 access token도 즉시 멈춘다. 유예 구간은 없다(명세대로). 그래서 새 refresh 토큰을 담은 응답이 네트워크에서 유실되어 클라이언트가 옛 토큰으로 재시도하면, 그 세션은 재사용으로 판정되어 폐기되고 사용자는 다시 로그인해야 한다. 클라이언트는 reissue를 한 번에 하나만, 응답을 받기 전에는 재시도하지 않도록 직렬화해야 한다.
- 끝난 세션(만료·폐기)은 기록을 7일 동안 둔다. 그 기간에는 도난된 옛 토큰의 재사용을 알아볼 수 있다. 그 뒤 로그인과 reissue 요청의 약 1/32에서 요청 경로 밖(백그라운드)으로 한 번에 200행까지 지운다. 별도의 정리 작업을 돌릴 필요는 없다.
- 유휴 수명(`refresh_idle_secs`)과 절대 수명(`refresh_absolute_secs`) 중 먼저 오는 쪽에서 끝난다. `aip_migrate::session_policy`의 기본값(7일 / 30일)을 쓰고, 초 단위 부분 재정의가 가능하다.
- 로그아웃은 쿠키를 지우고 그 세션을 폐기한다.
- 계정 비활성화(`aip service accounts disable`), principal 폐기(`aip service principal revoke`), 비밀번호 재설정은 기존 토큰을 모두 멈춘다(principal의 `min_iat` 하한 또는 세션 폐기).

## 설정

```json
"accounts": {
  "actor": "Member",
  "signing_key_file": "signing.pem",
  "kid": "acct-1",
  "signup": "open",
  "actor_fields": {"email": "email", "display_name": "name"},
  "mail": {"integration": "mail_send"}
}
```

토큰 모드(기본)는 `actor`, `signing_key_file`, `kid`만 필수다. 쿠키 모드는 `actor`만 필수다. 나머지는 생략하면 기본값이고, 쓰면 그 값만 바뀐다(부분 재정의). 모르는 키는 모든 단계에서 거부한다. `aip service preflight`의 `effectiveConfig`와 `aip service config-diff`의 `accounts.*` 항목이 실제 적용값과 출처(default/explicit)를 보여 주며, 경로, 키 이름, 비밀은 담지 않는다.

| 키 | 기본 | 범위·비고 |
|---|---|---|
| `signup` | `closed` | `open`이면 도달 가능한 누구나 가입. 닫힌 동안 `/auth/signup`과 `/auth/check-email`은 403 `signup_closed`이고 계정은 `aip service accounts create`로 만든다 |
| `actor_fields` | 없음 | resource actor일 때 actor 행에 채울 컬럼(`email`, `display_name`, `role`, `email_verified`). actor 리소스의 필수 필드가 여기 매핑되지 않으면 시작할 때 거부한다. managed principal 배포에서는 쓸 수 없다 |
| `default_role` | 없음 | `actor_fields.role`이 있을 때 모든 새 계정의 값. 요청 필드가 아니다 |
| `password` | 8~128자 | `min_chars`는 8 미만 불가 |
| `name` | 2~50자 | `display_name`이 있을 때만 |
| `session.mode` | `token` | `token` 또는 `cookie`. `cookie`는 서버 세션 쿠키 모드(위 절)이고 이때 `signing_key_file`, `kid`, `access_ttl_secs`는 쓸 수 없다 |
| `session.access_ttl_secs` | 900 | 1~900. 외부 JWT 프로필 상한을 넘길 수 없다. 토큰 모드 전용 |
| `session.refresh_idle_secs` | 604800 (7일) | 60 이상. 쿠키 모드에서는 세션의 유휴 수명 |
| `session.refresh_absolute_secs` | 2592000 (30일) | idle 이상, 365일 이하 |
| `session.cookie` | `refresh_token`, `/auth`, Secure, `SameSite=Lax`(쿠키 모드: `__Host-aip_session`, `/`. `secure:false`이면 `aip_session`) | `secure:false`는 `insecure_loopback_test:true`와 함께일 때만. `SameSite`는 `Lax`·`Strict`·`None`(대소문자 그대로, 소문자 `none`은 시작할 때 거부). `None`은 Secure가 필요하다 |
| `mail` | 없음 | 없으면 메일 경로는 404. `integration`은 `workers.integrations`의 POST JSON 엔드포인트이고 `{to, template, code, expires_in_secs}`를 받는다. `code_ttl_secs` 300, `reset_ttl_secs` 600, `max_attempts` 5(코드 하나당 틀릴 수 있는 횟수), `resend_interval_secs` 60, `recovery_max_failures` 10과 `recovery_window_secs` 3600(코드를 다시 발급해도 초기화되지 않는 계정 단위 누적 한도) |
| `rate_limit` | `global_per_minute` 600, `per_email_per_minute` 10 | `/auth/*`는 서비스 자체 rate limit 밖에 있어 이 provider가 따로 제한한다. 해싱·메일·코드 검증을 하는 경로(login, signup, password, email)가 분당 `global_per_minute`를 함께 쓰고, 읽기만 하는 경로(check-email, reissue, logout)는 그 5배를 따로 쓴다. 주소를 본문에 담는 요청은 주소별로도 제한한다. 넘으면 429 `rate_limited` |
| `api_keys` | `enabled:false`, `max_lifetime_days:365` | 1~3650 |
| `login_lockout` | 10회, 300초 | |

## 서버 세션 쿠키 모드

`accounts.session.mode: "cookie"`는 기본 토큰 세션 대신 고르는 명시적 선택지다. 로그인하면 서비스가 불투명한 세션 쿠키 하나를 주고, 브라우저(또는 쿠키를 들고 있는 클라이언트)가 그 쿠키만으로 일반 서비스 요청(`/read`, `/apply`, `/operation` 등)을 인증한다. access token도 서명 키도 없다. 토큰 세션이 필요한 앱(모바일, 다른 도메인의 API 호출)은 기본값을 그대로 쓴다.

```json
"accounts": {
  "actor": "Member",
  "session": {"mode": "cookie"},
  "signup": "open",
  "actor_fields": {"email": "email", "display_name": "name"}
}
```

- **설정.** `signing_key_file`, `kid`, `session.access_ttl_secs`는 토큰 모드에서만 필요하거나 의미가 있다. 쿠키 모드에서 이 셋을 쓰면 시작할 때 거부한다(토큰을 발급하지 않는데 서명 키를 받아 두면 쓰이지 않는 비밀이 남는다). 토큰 모드는 `signing_key_file`과 `kid`를 여전히 요구한다. 쿠키 이름 기본값은 `__Host-aip_session`이다. `__Host-` 접두어는 브라우저가 `Secure`, `Path=/`, `Domain` 없음일 때만 쿠키를 받게 하므로(이 서비스는 `Domain`을 쓰지 않는다) 형제 서브도메인이 같은 이름의 쿠키를 심거나 덮어쓸 수 없다. `secure:false`(로컬 시험용)이면 접두어를 붙이지 않은 `aip_session`이다. 경로는 `/`이고 다른 값은 거부한다(일반 서비스 경로 전체에 실려야 한다). `Secure`와 `SameSite` 기본값(`Secure`, `Lax`)과 `insecure_loopback_test`는 토큰 모드와 같다. `aip service preflight`의 `effectiveConfig`는 `accounts.session.mode`와 출처를 보여 주고, 쿠키 모드에서는 `access_ttl_secs`를 보여 주지 않는다. 모드를 바꾸면 이미 발급된 세션은 새 모드에서 쓸 수 없으므로(쿠키 세션은 토큰으로, 토큰 세션은 쿠키로 인정되지 않는다) 다시 로그인해야 한다.
- **쿠키 값.** 약 244비트 난수(UUIDv4 둘의 난수 부분 122비트씩, 64자리 소문자 16진수). 서버에는 digest만 저장한다. 기존 `aip_auth_refresh_tokens`와 `aip_auth_sessions`를 쓰고 새 테이블은 없다. digest는 쿠키 전용 도메인(`SHA-256("aip-session-cookie:" + 값)`)이라, 같은 값이 refresh 토큰으로 쓰이지 않고(모드를 토큰으로 되돌려도 그 행은 refresh 토큰으로 알려지지 않는다) refresh 토큰이 쿠키로 쓰이지도 않는다. 모드를 바꾸기 전의 세션은 새 모드에서 모두 무효이고, 남은 행은 기존 정리 규칙으로 지워진다.
- **수명.** `refresh_idle_secs`가 유휴 수명이고 사용할 때마다 뒤로 밀린다(슬라이딩). 잦은 요청마다 쓰지 않도록 남은 유휴 시간이 `idle - clamp(idle/10, 1, 60)`초보다 줄었을 때만 기록하고, 절대 수명(`refresh_absolute_secs`)을 넘겨서는 밀리지 않는다. 쿠키 `Max-Age`는 절대 수명이다.
- **무효화.** 로그아웃, 비밀번호 재설정, 계정 비활성화(`accounts disable`), principal 폐기(`principal revoke`), 세션 직접 폐기는 토큰 모드와 같은 규칙으로 쿠키 세션을 끝낸다. 요청마다 세션 행(폐기, 유휴, 절대 만료)과 principal(`enabled`, `min_iat`)을 다시 확인하고, 그 뒤 principal 해석과 권한 검사는 토큰 모드와 같은 경로(`aip_auth::AuthenticatorImpl`)다. 외부 IdP 토큰은 쿠키 세션 옆에서 그대로 동작한다.
- **로그인 응답.** `{"ok":true,"token_type":"Cookie","expires_at":<유휴 기간 끝 unix 초>}` + `Set-Cookie: __Host-aip_session=<값>; Max-Age=<절대 수명>; Path=/; HttpOnly; Secure; SameSite=Lax`. `access_token` 필드가 없다. 가입도 같다.
- **`/auth/reissue`.** 토큰을 새로 만들 것이 없으므로 세션 상태 확인이다. 살아 있으면 200 `{"ok":true,"token_type":"Cookie","expires_at":...}`(쿠키는 회전하지 않고 Set-Cookie도 없다, 유휴 기간은 밀린다). 끝났으면 401 `session_ended`와 쿠키를 지우는 Set-Cookie, 쿠키가 없으면 401 `session_missing`이다.
- **CSRF 방어.** 쿠키는 브라우저가 자동으로 붙이므로, 쿠키만으로는 인증하지 않는다. 요청에 **`X-AIP-Session: 1` 헤더가 정확히 한 번 있어야** 쿠키가 자격 증명으로 인정되고, 없으면 쿠키가 없는 익명 요청으로 처리한다. 다른 사이트의 폼, 링크, `<img>`는 커스텀 헤더를 붙일 수 없고, `fetch`로 붙이면 CORS preflight가 먼저 나가는데 preflight는 `cors.allowed_origins`에 있는 Origin에만 통과하며 기존 Origin 허용 목록이 나머지를 거부한다. `SameSite=Lax`(기본)가 두 번째 방어선이다. 토큰 없는 방식에서 가장 단순하고 견고한 방어로 이것을 골랐다. 별도 CSRF 토큰 발급·회전·저장이 필요 없고, 서버가 상태를 더 들고 있지 않다. 쿠키가 둘 이상이거나 같은 이름의 쿠키가 둘 이상이거나 `Authorization` 헤더가 이미 있거나 `/auth/*` 경로이면 쿠키를 자격 증명으로 쓰지 않는다. `/auth/logout`과 `/auth/reissue`도 쿠키 모드에서는 이 헤더가 필요하다(없으면 403 `session_header_required`). 세션이 있는 메일·비밀번호 경로(`/auth/email/*`, `/auth/password*`)는 쿠키가 bearer를 대신하되 헤더가 있을 때만이고, 없으면 세션 없는 복구 변형으로 처리한다.
- **CORS.** 쿠키 모드에서 preflight는 `x-aip-session`을 허용 헤더에 더하고 `Access-Control-Allow-Credentials: true`를 준다. 서비스 JSON 경로의 실제 응답(거절 포함)에도 같은 헤더가 붙는다. 어느 응답에도 이 헤더는 정확히 한 번만 나간다(브라우저는 `true, true`를 거부한다). SSE 응답과 정적 마운트 응답에는 이 헤더가 붙지 않으므로, 쿠키 모드의 다른 사이트(cross-origin) 사용은 JSON 경로까지만 지원한다. 토큰 모드와 다른 배포에서는 응답이 한 바이트도 바뀌지 않는다. 다른 사이트에서 쓰려면 `cors.allowed_origins`에 그 Origin을 넣고 쿠키 `same_site`를 `None`(Secure 필요)으로 둔다. 이때 위의 헤더 검사와 Origin 허용 목록이 CSRF 방어의 전부이니 같은 사이트 배포(`Lax`)를 권한다.
- **전송 계층 변경.** `engine/aip-transport`의 요청 헤더 해석에 작은 단계가 하나 더해졌다: 위 조건을 만족하는 쿠키를 provider가 알아보는 합성 bearer(`aips_<값>`)로 바꿔 기존 인증 경로에 넘긴다. 쿠키 모드가 꺼져 있으면(기본, MySQL 포함) 이 단계는 실행되지 않는다. 쿠키 모드에서 `Authorization: Bearer aips_<값>`을 직접 보내도 같은 세션으로 인정된다(쿠키 값은 어차피 비밀이다). 토큰 모드에서 `aips_`는 형식이 틀린 bearer일 뿐이다.
- **끝난 쿠키.** 유휴 수명이 끝났거나 다른 곳에서 로그아웃·비밀번호 재설정이 일어난 쿠키는 브라우저에 남아 있을 수 있다(`Max-Age`는 절대 수명이다). 마커와 함께 그런 쿠키를 낸 서비스 요청은 `401 WIRE.UNAUTHENTICATED`로 거절하고, 같은 응답에 쿠키를 지우는 `Set-Cookie`(`Max-Age=0`)를 한 번 붙인다. 마커가 없으면 쿠키를 쓰지 않으므로 거절도 지움도 없다. 세션 없이도 동작하는 메일·비밀번호 경로(`/auth/email/verification`, `/auth/password/verification`, `/auth/password`)는 끝난 쿠키를 쿠키 없음으로 보고 세션 없는 복구 변형으로 처리하고 쿠키를 지운다. 그래서 오래 들어오지 않아 쿠키가 죽은 사용자도 비밀번호를 찾을 수 있다. 세션이 꼭 필요한 경로(`/auth/email/verify`)는 401과 쿠키 지움이다. SDK는 로그인, 가입, 복구 경로에는 마커와 쿠키를 붙이지 않는다.
- **열려 있는 스트림.** 열려 있는 SSE·WebSocket 구독은 주기적으로 세션을 다시 확인하고, 그 확인이 유휴 기간을 민다. 구독이 열려 있는 동안 세션은 유휴로 끝나지 않고 절대 수명에서만 끝난다.
- **한계.** 헤더를 붙일 수 없는 요청은 쿠키로 인증되지 않는다: 브라우저의 `WebSocket`, `EventSource`, 주소창 이동, `<img>`·`<a>`. 이런 경로(실시간 구독, 정적 마운트의 보호된 자원)가 필요한 앱은 토큰 모드를 쓴다. 로그인 없는 정적 자원은 영향이 없다.

## HTTP 경로

`/auth/{check-email,signup,login,reissue,logout,email/verification,email/verify,password/verification,password}`. 응답 본문과 Set-Cookie 형태, 오류 코드 문자열은 MySQL `credentials` 경로와 같다(SDK 하나가 두 adapter에 쓰인다). 성공: `{"ok":true,"access_token","expires_at","token_type":"Bearer"}` + `Set-Cookie: <name>=<token>; Max-Age=..; Path=..; HttpOnly; Secure; SameSite=..`(refresh 토큰은 본문에 없다). 실패: `{"ok":false,"code","reason"}`.

PostgreSQL에서만 더해지는 것(기존 필드 이름은 바꾸지 않았다):

- 새 reason: `signup_closed`(403), `resend_too_soon`과 `rate_limited`(429), `name_required`와 `account_invalid`(422), `too_many_attempts`(429).
- 세션 없이 쓰는 복구 변형: `/auth/email/verification {email}`은 주소 존재와 무관하게 항상 같은 200이고, 메일은 그 응답을 보낸 뒤에 보낸다(발송 실패도 응답에 나타나지 않고, 로그에는 주소 없이 한 줄만 남는다). `/auth/password/verification {email, code}`는 reset 토큰을 주고(없는 주소, 잠긴 코드는 틀린 코드와 같은 답), `/auth/password {email, reset_token, new_password}`는 모든 세션을 끝내고 principal `min_iat`를 올린다. 토큰이 맞아 보일 때만 새 비밀번호를 해시한다. 세션(bearer)이 있는 변형은 MySQL과 같고, 비밀번호 변경은 다른 세션만 끝내고 현재 세션은 유지한다.
- 코드 길이: 세션 없이 요청한 복구 코드는 8자리, 세션이 있는 요청의 코드는 MySQL과 같은 6자리다. 검증 경로는 둘 다 받는다.
- 메일 코드는 `max_attempts`번 틀리면 잠기고, 맞는 코드도 받지 않는다. 그와 별개로 계정 단위로 `recovery_window_secs` 안에 `recovery_max_failures`번 틀리면 새 코드를 받아도 그 창이 끝날 때까지 복구가 잠긴다(응답은 틀린 코드와 같다). 새 코드는 `resend_interval_secs` 뒤에만 발급한다.
- 비밀번호 재설정은 `aip service accounts disable`과 같은 방식으로 principal `min_iat`를 다음 초로 올리고, 그 초가 지난 뒤에 200을 돌려준다(최대 약 1초 지연). 그래서 응답 직후의 로그인이 바닥값 때문에 거부되지 않는다.
- 주소 검사는 이 provider에서 더 엄격하다: 로컬 부분은 영문·숫자와 `._%+-`만(앞뒤·연속 점 불가), 도메인은 ASCII 라벨 두 개 이상(국제화 도메인은 `xn--` 형태)이고 마지막 라벨이 숫자만이면 안 된다. `< > , ; " ( )` 등은 거부한다.

## API key

`accounts.api_keys.enabled: true`일 때, 이미 바인딩된 principal(내장 계정이든 `principal bind`로 묶은 외부 principal이든)에 key를 발급한다. 권한은 그 principal의 actor 그대로이고 더 넓어지지 않는다. bearer 값은 `aipk_<keyid>_<secret>`이고 secret은 저장하지 않으며(SHA-256 digest만), 비교는 상수 시간이다. 모든 key는 만료된다(기본과 상한이 `max_lifetime_days`).

```
aip service api-key --config service.json issue --subject <principal subject> [--label L] [--ttl-days N]
aip service api-key --config service.json list  [--subject S]
aip service api-key --config service.json rotate --key-id ID [--ttl-days N]   # 새 key 발급, 옛 key는 즉시 폐기
aip service api-key --config service.json revoke --key-id ID
```

`issue`와 `rotate`만 bearer 값을 한 번 출력한다. principal이 폐기(`enabled=false` 또는 `min_iat`)되면 그 key도 즉시 거부된다. `accounts.api_keys`가 꺼져 있으면 발급 명령과 bearer 모두 거부한다.

## 내장 계정의 발급자 (`accounts.issuer`)

기본은 위와 같다: 계정 토큰은 `auth.issuer`를 쓰고, principal도 `(auth.issuer, 계정 id)`다. `accounts.issuer`는 **선택**이고, 쓰지 않은 설정은 바이트 단위로 이전과 같게 동작한다(`auth.issuers`를 함께 써도 마찬가지다).

`accounts.issuer`를 쓰면 내장 계정이 자기 발급자 값을 가진다. 계정 principal은 `(accounts.issuer, 계정 id)`이고 토큰의 `iss`도 그 값이다. 외부 토큰은 어떤 발급자든 이 공간에 닿을 수 없다. 외부 토큰의 principal은 자기 `iss`의 공간에서만 찾기 때문이다. 이름 충돌을 조회로 막는 대신 공간을 나눠서 막는 방식이다. 이 모드에서는 다음이 성립한다.

- `accounts.kid`로 서명하지 않은 토큰이 `iss`로 `accounts.issuer`를 주장하면 거부한다(`auth.principal_unbound`). 키 집합에 다른 키가 섞여 있어도 계정이 되지 않는다.
- 계정 id 충돌 검사(`refuse_account_subject`)는 필요 없어서 외부 토큰에 적용하지 않는다. 공간이 다르다.
- `accounts.issuer`는 `auth.issuer`와 달라야 한다.

| `session.mode` | `accounts.issuer`의 값 | 키 집합 |
|---|---|---|
| `token` | `auth.issuers` 항목 정확히 하나의 `issuer`와 같아야 한다 | 그 항목의 `jwks`에 `accounts.kid`의 공개 키가 있어야 한다. 시작할 때 서명한 확인 토큰이 이 항목의 audience(첫 값)로 검증을 통과해야 서비스가 시작한다 |
| `cookie` | 어떤 `auth.issuers` 항목과도 같지 않은 값. 토큰이 없어서 검증할 키 집합이 없고 이 값은 공간의 이름일 뿐이다 | 없음 |

```json
"auth": {"issuer": "https://idp.example/", "audience": "aip-api", "jwks": {"kind": "https", "url": "https://idp.example/jwks"},
         "issuers": [{"name": "accounts", "issuer": "https://accounts.example.internal", "audience": "aip-api",
                      "jwks": {"kind": "file", "path": "jwks-accounts.json"}}]},
"accounts": {"actor": "Member", "signing_key_file": "signing.pem", "kid": "acct-1", "issuer": "https://accounts.example.internal"}
```

운영 명령도 이 공간을 따른다: `accounts create|disable|enable`과 `api-key`는 계정의 발급자(`accounts.issuer`, 없으면 `auth.issuer`)를 쓴다. `accounts disable`이 폐기한 principal과 `accounts enable`이 되살리는 principal은 같은 계정 공간의 행이고, 같은 subject 문자열을 가진 외부 발급자의 principal은 두 명령 모두 건드리지 않는다. `auth.issuers`가 설정돼 있으면 `principal bind|revoke`는 `--issuer`를 생략할 수 없다(생략이 조용히 `auth.issuer`를 뜻하지 않게 하려는 것이다). `principal bind|revoke`는 계정 공간을 **거부한다**(`BAD_PRINCIPAL`). 계정 principal은 `accounts` 명령만 만든다. 외부 principal이 API key를 가지려면 `api-key issue --subject <sub> --issuer <이름 또는 URL>`로 발급자를 지정한다(생략하면 계정의 발급자). key는 발급한 principal의 발급자와 권한을 그대로 따른다.

`accounts.issuer`를 새로 쓰는 것은 기존 계정이 없는 배포에서 권장한다. 이미 계정이 있는 배포에 나중에 켜면 기존 principal이 `auth.issuer` 공간에 있어 새 공간에서 보이지 않는다. 이 이동은 자동으로 하지 않고 구현하지 않았다(확인 필요: 이전 절차가 필요하면 별도로 정한다).

## 한 사람의 여러 로그인 (운영자가 연결한다)

한 사람이 발급자 둘 이상으로 로그인하는 것(직원용 IdP와 파트너 IdP, 내장 계정과 회사 IdP)은 **운영자의 명시적 연결로만** 한 actor가 된다. 서비스는 이메일 주소, `sub` 값, 이름이 같다는 이유로 두 principal을 같은 사람으로 묶지 않는다. 같은 `sub`도 발급자가 다르면 서로 다른 principal이다(아래 한계).

```
aip service principal --config service.json bind --issuer staff   --subject carol          --actor 501
aip service principal --config service.json bind --issuer partner --subject carol-partner --actor 501
aip service principal --config service.json bind                  --subject carol          --actor 501   # auth.issuer
```

- principal마다 `enabled`, `min_iat`, 폐기가 따로다. 한 로그인을 `principal revoke --issuer`로 끊어도 같은 actor의 다른 로그인은 그대로다.
- 이미 묶인 `(issuer, subject)`를 다른 actor에 다시 묶는 것은 거부한다(`PRINCIPAL_CONFLICT`). actor는 옮기지 않으므로 연결이 조용히 바뀌지 않는다.
- 내장 계정의 actor에 외부 principal을 묶으려면 같은 명령을 쓴다. 계정 자신의 principal은 `accounts` 명령이 관리하고 `principal bind|revoke`는 `accounts.issuer` 공간을 거부한다.

**삭제(erase)의 한계.** `privacy erase`는 **actor 하나**를 닫는다. 그 actor에 묶인 모든 principal(발급자와 무관하게 `aip_principals.actor_id`가 같은 행)을 폐기하고 계정을 CLOSED로 바꾼다. 서비스는 두 actor가 같은 사람이라는 것을 알지 못한다. 그래서:

- 같은 사람이 발급자마다 **따로** actor를 갖고 있으면(연결하지 않은 경우) 한 actor를 지워도 다른 actor의 데이터와 principal은 그대로다. 사람 단위 삭제는 운영자가 actor마다 실행해야 한다.
- 운영자가 나중에 연결한 principal은, 연결 시점이 삭제 뒤이면 삭제가 폐기하지 못한다(닫힌 actor에 새 principal을 묶는 것은 기존 "미수용 경계"다).
- IdP 쪽 계정과 IdP가 보관한 개인정보는 서비스가 지우지 않는다. 외부 IdP 자체의 삭제는 그 제공자에서 한다.
- 연결 정보(어느 issuer·subject가 어느 actor인지)를 자동으로 찾아 주는 기능은 없다. 삭제 대상을 정할 때 `aip_principals`를 `actor_id`로 조회하는 것은 운영자의 몫이다.

이 한계는 자동 병합을 하지 않는다는 결정의 직접적인 결과이고(오병합은 한 사람의 데이터를 다른 사람에게 보이는 사고라서 병합보다 분리가 안전하다), 자동 병합이나 사람 단위 삭제 명령은 지원하지 않는다.

## 한계와 운영 주의

- **요청 빈도 제한은 서비스 앞단에서도 하는 것을 권장한다.** `/auth/*`는 서비스 자체 admission 밖에 있고 전송 계층이 이 provider에 클라이언트 주소를 넘기지 않는다. 그래서 위 `rate_limit`은 프로세스 단위이고 전체와 주소(이메일)별로만 제한한다. 익명 호출자 하나가 전체 예산을 써 버려 다른 사용자의 로그인을 느리게 하거나 429를 받게 만들 수 있다. 클라이언트 IP별 제한(reverse proxy, WAF)을 앞에 두어야 이를 막을 수 있다. 여러 인스턴스를 돌리면 한도는 인스턴스마다 따로 센다.
- **이메일 기준 잠금은 서비스 거부에 쓰일 수 있다.** 로그인 연속 실패 잠금(`login_lockout`)과 주소별 rate limit은 주소로 센다. 남의 주소로 틀린 로그인을 보내 그 계정을 `lock_secs` 동안 잠글 수 있고, 잠금 중에는 올바른 비밀번호도 같은 401이다. 유효한 refresh 쿠키를 가진 기기를 예외로 두지 않았다. 잠금 시간을 짧게 잡고 앞단의 IP 제한과 함께 쓴다.
- **이미 큐에 들어간 durable job은 API key 폐기나 로그아웃 뒤에도 실행된다.** job은 요청 시점의 principal grant(issuer, subject, actor, `min_iat` 기준)를 담고, 그 grant에는 key id나 로그인 세션 id가 없다. 실행할 때는 기존 외부 JWT와 같은 규칙으로 principal의 `enabled`와 `min_iat`만 다시 확인한다. 따라서 개별 API key 폐기, key 교체, 로그아웃은 이미 큐에 있는 job을 멈추지 못한다. 멈추려면 principal을 폐기하거나(`aip service principal revoke`, `accounts disable`) 비밀번호를 재설정해 `min_iat`를 올려야 한다. grant 형식은 바꾸지 않았다.
- **쿠키 경로의 CSRF.** `/auth/reissue`와 `/auth/logout`은 쿠키로 인증하고 본문이 비어 있어도 받는다(공유 전송 계층의 동작이고 MySQL 경로와 같다). 기본 `SameSite=Lax`에서는 교차 사이트 POST에 쿠키가 실리지 않는다. `SameSite=None`으로 배포하면 서비스 앞단이나 앱에서 Origin 검사와 CSRF 방어를 따로 해야 한다.
- `accounts.kid`는 `auth.jwks`의 다른 키와 겹치면 안 된다(위 "동작" 참고).
- 내장 계정과 외부 IdP는 같은 `(issuer, subject)` 공간을 쓴다(계정 토큰이 `auth.issuer`를 그대로 쓰기 때문이다). 그래서 `accounts`가 켜져 있으면 다른 키로 서명된 토큰의 `sub`가 내장 계정 id이면 그 토큰은 계정이 아니라 "바인딩 없는 subject"로 거부한다(`auth.principal_unbound`, 다른 바인딩 없는 subject와 같은 응답이라 어떤 값이 계정 id인지 드러나지 않는다). 계정 id는 무작위 uuid이므로 정상 IdP의 `sub`와 겹치지 않는다. 운영자가 `principal bind`로 묶은 외부 principal은 그대로 동작한다. 계정의 공간을 아예 따로 두려면 `accounts.issuer`를 쓴다(아래 "내장 계정의 발급자").
- 없는 주소와 있는 주소의 처리 시간을 같게 하려는 조치(같은 해시 계산, 같은 트랜잭션 모양, 메일은 응답 뒤에)를 했지만, 데이터베이스 쓰기 한두 번 차이는 남는다. 시간 측정으로 주소 존재를 완전히 숨긴다고 보장하지 않는다.

## 운영 명령

```
aip service provision --config service.json                    # 계정 테이블 설치(migration 역할)
aip service accounts --config service.json create --email E [--name N] --password-env VAR
aip service accounts --config service.json show|disable|enable --email E
```

비밀번호는 환경 변수 이름으로만 받는다(인자, 셸 기록에 남지 않는다). `disable`은 로그인 거부, 세션 전부 폐기, principal 폐기를 한다. `enable`은 다시 로그인하게 할 뿐 끝난 세션과 토큰은 되살리지 않는다.

## 검증한 것

실제 PostgreSQL 17과 실제 `aip service serve` 프로세스를 상대로 `crates/aip-cli/tests/pg_accounts_http.rs`가 확인한다: 가입, 로그인, 토큰 클레임과 쿠키 속성, 계정 자신의 actor로 읽기, refresh 회전과 재사용 시 세션 폐기, 로그아웃, 없는 주소와 틀린 비밀번호의 동일한 답, 호출자가 고른 actor·role 거부, 복구 코드의 시도 제한과 `min_iat` 하한, 비밀번호 변경 시 다른 세션 종료, 유휴·절대 만료, 비활성화와 폐기된 principal, 로그인 잠금, 복구 실패의 누적 한도(코드를 다시 발급해도 초기화되지 않음), 주소별·전체 rate limit, 메일 제공자 실패가 세션 없는 복구 응답에 드러나지 않음, `sid` 클레임이 있는 외부 토큰과 `kid`로 정하는 내장 세션, 끝난 세션의 정리, 여러 프로세스의 동시 설치, API key 발급·만료·교체·폐기, 외부 IdP 토큰 경로 불변. 설정 기본값, 부분 재정의, 모르는 키, 하한은 `accounts_config`의 단위 테스트가 확인한다.

## 남은 것, 지원하지 않는 것

- 쿠키 모드의 한계: 헤더를 붙일 수 없는 요청(브라우저 WebSocket·EventSource, 주소창 이동)은 쿠키로 인증되지 않는다. 쿠키 모드에는 access token이 없으므로 토큰을 넘겨받아야 하는 별도 전송(WebSocket 구독 등)은 토큰 모드에서만 쓸 수 있다. `Authorization: Bearer aips_<값>` 직접 사용은 동작하지만 문서화된 계약으로 약속하지 않는다.
- MySQL/MariaDB에는 쿠키 모드가 없다(`accounts`가 없다).
- external storage 배포, MySQL/MariaDB 배포(`accounts` 섹션).
- 로그인 중 현재 비밀번호를 입력해 바꾸는 경로. 변경은 메일 코드 → reset 토큰 경로만 있다.
- 메일 인증 상태를 정책에서 쓰려면 `actor_fields.email_verified`로 actor의 Bool 필드를 매핑해야 한다. 매핑이 없으면 인증 여부는 `aip service accounts show`에서만 보인다.
- 사용자 삭제, 이메일 변경, 소셜 로그인, MFA. 이 문서에 없는 것은 없는 것이다.
- 메일 전송은 `workers.integrations` 엔드포인트 호출뿐이다. 전달 확인과 재시도는 메일 제공자의 몫이다.
- `SUPPORT.md`의 "로그인, 가입, refresh" 행은 이 기능 이전 기준(외부 IdP)으로 적혀 있다. 이 기능을 1.0 보장 범위에 넣을지와 그 행의 재분류는 출시 담당자의 결정이다.

쿠키 모드는 같은 파일의 네 시험이 확인한다: 쿠키만으로 계정 자신의 actor로 읽기, 헤더 없음·틀린 값·중복 쿠키·대문자 쿠키·토큰 모드 서버의 쿠키는 익명 요청, 헤더 없는 logout·reissue 거부, 슬라이딩 유휴 수명과 고정 절대 종료, 로그아웃·비밀번호 변경·재설정·비활성화가 쿠키 세션을 끝냄, 토큰 모드가 쿠키와 헤더의 영향을 받지 않음. CORS 허용 헤더가 preflight(일반 경로, REST 별칭, `/auth/*`)와 실제 응답에서 원시 응답 기준으로 정확히 한 번 나가는지와 토큰 모드·`accounts` 없는 배포의 응답이 그대로인지, 끝난 쿠키의 지움과 세션 없는 복구 경로의 동작, 쿠키 전용 digest 도메인도 같은 파일이 확인한다. 설정 경계는 `accounts_config` 단위 시험과 `effective_config` 해석 시험이 확인한다.

TypeScript와 Python SDK의 계정 클라이언트(`product/SDK.md`)는 같은 실제 서버를 상대로 `product/tests/sdk-accounts-service.test.mjs`가 확인한다: 가입, 로그인, 생성 binding 읽기(계정 자신의 actor), 실제 access token 만료와 재발급 한 번, 서버 쪽 세션 종료, 로그아웃, API 키, 세션 없는 비밀번호 복구(8자리 코드), `signup_closed`·`resend_too_soon`·`too_many_attempts` 같은 새 reason의 typed 오류. 쿠키 모드(`session: "cookie"`)는 별도 서비스를 띄워 같은 여정을 두 SDK로 돈다: 쿠키만으로 읽기, 상태 확인, 유휴 종료(`session-ended`), 로그아웃, 비밀번호 재설정으로 다른 기기 세션 종료.
