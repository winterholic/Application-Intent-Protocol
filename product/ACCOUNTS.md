# 내장 계정 provider (PostgreSQL)

`service.json`에 `accounts` 섹션을 넣으면 서비스가 직접 가입, 로그인, refresh 세션, 메일 인증, 비밀번호 재설정, API key를 처리한다. 앱은 비밀번호 해시, refresh 토큰 저장, JWT 서명, 세션 폐기 코드를 쓰지 않는다. 외부 IdP를 쓰는 배포는 이 섹션 없이 그대로 동작하고, 같은 서비스에서 둘을 함께 쓸 수도 있다.

이 문서는 실제로 구현하고 검증한 범위만 적는다. 지원하지 않는 것은 마지막 절에 따로 적었다.

## 지원 범위

| 항목 | 상태 |
|---|---|
| PostgreSQL 배포 (`database_adapter` 생략 또는 `postgres`) | 지원. MySQL/MariaDB 배포에서 `accounts`를 쓰면 `ACCOUNTS_UNSUPPORTED`로 거부한다. 그쪽의 비밀번호 로그인은 기존 `credentials` 설정이고, 이 섹션은 그 설정을 읽지도 바꾸지도 않는다 |
| managed principal(`actor`)과 resource actor(`actor Member`) | 지원. 숫자 id와 uuid id 모두 |
| external storage 배포 | 지원하지 않음. 서비스가 actor 행을 만들 수 없어 시작할 때 `ACCOUNTS_UNSUPPORTED`로 거부한다 |
| 세션 쿠키 모드(기본) | 지원: RS256 `at+jwt` access token(900초 이하) + HttpOnly refresh 쿠키 |
| opaque server-session 쿠키 모드 | 구현하지 않음(아래 "남은 것") |

## 동작

계정은 actor 행과 `aip_principals` 바인딩(`issuer = auth.issuer`, `subject = 계정 id`)으로 만들어진다. 요청이 들어오면 외부 IdP 토큰과 같은 경로(`aip_auth::AuthenticatorImpl`)가 principal을 찾아 actor로 실행한다. 그래서 정책(`rows read when owner = actor`)은 계정이 만든 토큰에도 똑같이 적용되고, 호출자가 actor, role, tenant를 본문이나 헤더로 고를 방법이 없다. `signup`은 허용 키 밖의 필드(`role`, `actor`, `user_id` 등)를 422로 거부한다.

토큰은 `auth.issuer`와 `auth.audience`를 그대로 쓰고 `sid`(로그인 세션 id) 클레임을 더한다. 서명 공개키는 `auth.jwks`에 있어야 하고, 시작할 때 서명한 확인용 토큰이 검증을 통과하지 못하면 서비스가 시작하지 않는다. `sid`가 있는 토큰은 그 로그인 세션이 살아 있는 동안만 받아들인다. `sid`가 없는 토큰(외부 IdP가 발급한 것)은 기존 JWT 경로 그대로다.

### 저장소

새 테이블은 배포 스키마가 아니라 AIP 관리 인프라 스키마(`aip_infra_*`)에만 생긴다: `aip_accounts`, `aip_auth_sessions`, `aip_auth_refresh_tokens`, `aip_auth_challenges`, `aip_api_keys`. `accounts`가 없으면 아무것도 만들지 않는다. 앱 테이블, 정의 digest, 공개 카탈로그, 생성 산출물은 바뀌지 않는다. 설치는 `aip service provision --config ...`(migration 역할)이고, 서버 시작 때도 같은 DDL을 시도하며 권한이 없으면 이미 설치된 테이블을 받아들인다.

### 비밀번호

argon2id(19 MiB, t=2, p=1, 계정마다 임의 salt). 로그인은 없는 주소, 비활성 계정, 잠긴 계정, 틀린 비밀번호를 같은 401(`WIRE.UNAUTHENTICATED` / `invalid_credentials`)과 같은 계산량으로 답한다. 옛 해시의 파라미터가 지금 값보다 약하면 로그인 성공 때 다시 해시한다. 연속 실패 `login_lockout.max_failures`(기본 10)회면 `lock_secs`(기본 300초) 동안 잠기고, 잠금도 같은 답이다.

### refresh 세션

- refresh 토큰은 1회용이다. 쓰면 다음 토큰이 나오고(쿠키 교체), 이미 쓴 토큰을 다시 내면 그 로그인 세션 전체가 폐기된다(`refresh_token_reused`). 그 세션의 access token도 즉시 멈춘다.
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

`actor`, `signing_key_file`, `kid`만 필수다. 나머지는 생략하면 기본값이고, 쓰면 그 값만 바뀐다(부분 재정의). 모르는 키는 모든 단계에서 거부한다. `aip service preflight`의 `effectiveConfig`와 `aip service config-diff`의 `accounts.*` 항목이 실제 적용값과 출처(default/explicit)를 보여 주며, 경로, 키 이름, 비밀은 담지 않는다.

| 키 | 기본 | 범위·비고 |
|---|---|---|
| `signup` | `closed` | `open`이면 도달 가능한 누구나 가입. 닫힌 동안 `/auth/signup`과 `/auth/check-email`은 403 `signup_closed`이고 계정은 `aip service accounts create`로 만든다 |
| `actor_fields` | 없음 | resource actor일 때 actor 행에 채울 컬럼(`email`, `display_name`, `role`, `email_verified`). actor 리소스의 필수 필드가 여기 매핑되지 않으면 시작할 때 거부한다. managed principal 배포에서는 쓸 수 없다 |
| `default_role` | 없음 | `actor_fields.role`이 있을 때 모든 새 계정의 값. 요청 필드가 아니다 |
| `password` | 8~128자 | `min_chars`는 8 미만 불가 |
| `name` | 2~50자 | `display_name`이 있을 때만 |
| `session.access_ttl_secs` | 900 | 1~900. 외부 JWT 프로필 상한을 넘길 수 없다 |
| `session.refresh_idle_secs` | 604800 (7일) | 60 이상 |
| `session.refresh_absolute_secs` | 2592000 (30일) | idle 이상, 365일 이하 |
| `session.cookie` | `refresh_token`, `/auth`, Secure, `SameSite=Lax` | `secure:false`는 `insecure_loopback_test:true`와 함께일 때만. `SameSite=None`은 Secure가 필요하다 |
| `mail` | 없음 | 없으면 메일 경로는 404. `integration`은 `workers.integrations`의 POST JSON 엔드포인트이고 `{to, template, code, expires_in_secs}`를 받는다. `code_ttl_secs` 300, `reset_ttl_secs` 600, `max_attempts` 5, `resend_interval_secs` 60 |
| `api_keys` | `enabled:false`, `max_lifetime_days:365` | 1~3650 |
| `login_lockout` | 10회, 300초 | |

## HTTP 경로

`/auth/{check-email,signup,login,reissue,logout,email/verification,email/verify,password/verification,password}`. 응답 본문과 Set-Cookie 형태, 오류 코드 문자열은 MySQL `credentials` 경로와 같다(SDK 하나가 두 adapter에 쓰인다). 성공: `{"ok":true,"access_token","expires_at","token_type":"Bearer"}` + `Set-Cookie: <name>=<token>; Max-Age=..; Path=..; HttpOnly; Secure; SameSite=..`(refresh 토큰은 본문에 없다). 실패: `{"ok":false,"code","reason"}`.

PostgreSQL에서만 더해지는 것(기존 필드 이름은 바꾸지 않았다):

- 새 reason: `signup_closed`(403), `resend_too_soon`(429), `name_required`와 `account_invalid`(422), `too_many_attempts`(429).
- 세션 없이 쓰는 복구 변형: `/auth/email/verification {email}`은 주소 존재와 무관하게 항상 같은 200이다. `/auth/password/verification {email, code}`는 reset 토큰을 주고(없는 주소, 잠긴 코드는 틀린 코드와 같은 답), `/auth/password {email, reset_token, new_password}`는 모든 세션을 끝내고 principal `min_iat`를 올린다. 세션(bearer)이 있는 변형은 MySQL과 같고, 비밀번호 변경은 다른 세션만 끝내고 현재 세션은 유지한다.
- 메일 코드는 `max_attempts`번 틀리면 잠기고, 맞는 코드도 받지 않는다. 새 코드는 `resend_interval_secs` 뒤에만 발급한다.

## API key

`accounts.api_keys.enabled: true`일 때, 이미 바인딩된 principal(내장 계정이든 `principal bind`로 묶은 외부 principal이든)에 key를 발급한다. 권한은 그 principal의 actor 그대로이고 더 넓어지지 않는다. bearer 값은 `aipk_<keyid>_<secret>`이고 secret은 저장하지 않으며(SHA-256 digest만), 비교는 상수 시간이다. 모든 key는 만료된다(기본과 상한이 `max_lifetime_days`).

```
aip service api-key --config service.json issue --subject <principal subject> [--label L] [--ttl-days N]
aip service api-key --config service.json list  [--subject S]
aip service api-key --config service.json rotate --key-id ID [--ttl-days N]   # 새 key 발급, 옛 key는 즉시 폐기
aip service api-key --config service.json revoke --key-id ID
```

`issue`와 `rotate`만 bearer 값을 한 번 출력한다. principal이 폐기(`enabled=false` 또는 `min_iat`)되면 그 key도 즉시 거부된다. `accounts.api_keys`가 꺼져 있으면 발급 명령과 bearer 모두 거부한다.

## 운영 명령

```
aip service provision --config service.json                    # 계정 테이블 설치(migration 역할)
aip service accounts --config service.json create --email E [--name N] --password-env VAR
aip service accounts --config service.json show|disable|enable --email E
```

비밀번호는 환경 변수 이름으로만 받는다(인자, 셸 기록에 남지 않는다). `disable`은 로그인 거부, 세션 전부 폐기, principal 폐기를 한다. `enable`은 다시 로그인하게 할 뿐 끝난 세션과 토큰은 되살리지 않는다.

## 검증한 것

실제 PostgreSQL 17과 실제 `aip service serve` 프로세스를 상대로 `crates/aip-cli/tests/pg_accounts_http.rs`가 확인한다: 가입, 로그인, 토큰 클레임과 쿠키 속성, 계정 자신의 actor로 읽기, refresh 회전과 재사용 시 세션 폐기, 로그아웃, 없는 주소와 틀린 비밀번호의 동일한 답, 호출자가 고른 actor·role 거부, 복구 코드의 시도 제한과 `min_iat` 하한, 비밀번호 변경 시 다른 세션 종료, 유휴·절대 만료, 비활성화와 폐기된 principal, 로그인 잠금, API key 발급·만료·교체·폐기, 외부 IdP 토큰 경로 불변. 설정 기본값, 부분 재정의, 모르는 키, 하한은 `accounts_config`의 단위 테스트가 확인한다.

## 남은 것, 지원하지 않는 것

- opaque server-session 쿠키 모드는 없다. 기본 모드(access JWT + refresh 쿠키)만 구현했다.
- external storage 배포, MySQL/MariaDB 배포(`accounts` 섹션).
- 로그인 중 현재 비밀번호를 입력해 바꾸는 경로. 변경은 메일 코드 → reset 토큰 경로만 있다.
- 메일 인증 상태를 정책에서 쓰려면 `actor_fields.email_verified`로 actor의 Bool 필드를 매핑해야 한다. 매핑이 없으면 인증 여부는 `aip service accounts show`에서만 보인다.
- 사용자 삭제, 이메일 변경, 소셜 로그인, MFA. 이 문서에 없는 것은 없는 것이다.
- 메일 전송은 `workers.integrations` 엔드포인트 호출뿐이다. 전달 확인과 재시도는 메일 제공자의 몫이다.
- `SUPPORT.md`의 "로그인, 가입, refresh" 행은 이 기능 이전 기준(외부 IdP)으로 적혀 있다. 이 기능을 1.0 보장 범위에 넣을지와 그 행의 재분류는 출시 담당자의 결정이다.
