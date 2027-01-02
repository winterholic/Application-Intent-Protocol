# 외부 IdP 연결 runbook

`aip service`는 IdP가 발급한 access token을 검증만 한다. 로그인, refresh, 사용자 관리는 IdP와 앱의 몫이다. 이 문서는 실제 IdP(Auth0, Keycloak, Entra ID 등)를 연결하는 절차와, 계정 없이 로컬에서 검증한 범위를 구분해 적는다.

## 검증 상태

| 항목 | 상태 | 근거 |
|---|---|---|
| JWKS를 HTTPS로 받아 서명 검증, issuer·audience·`typ`·수명 검사 | 로컬 mock으로 검증됨 | `crates/aip-auth/src/idp_tests.rs`, `tests/jwt.rs` |
| discovery 문서(`/.well-known/openid-configuration`)의 `issuer`·`jwks_uri`를 설정에 옮기는 절차 | 로컬 mock으로 검증됨 | `discovery_document_yields_the_jwks_url_and_the_issuer_the_service_enforces` |
| 서명 키 회전(겹침 구간, kid 교체, 폐기된 kid 거부) | 로컬 mock으로 검증됨 | `a_new_signing_key_is_picked_up_without_a_restart_and_the_retired_key_stops_working` |
| IdP 장애 중 캐시된 키의 토큰, 알 수 없는 kid가 만든 갱신 실패 | 로컬 mock으로 검증됨 | `a_failed_refresh_for_an_unknown_kid_does_not_block_tokens_for_cached_keys`, `a_known_key_is_still_served_for_a_while_when_the_idp_is_down_after_the_cache_expired` |
| 모르는 kid에 대한 위조 토큰, 같은 kid에 다른 키 | 로컬 mock으로 검증됨 | `a_forged_token_for_an_unknown_kid_is_rejected_and_never_accepts_the_attacker_key` |
| 실제 Keycloak 26.2.5가 발급한 access token을 HTTPS JWKS로 검증하고 principal에 연결 | 실제 컨테이너로 검증됨 | `scripts/smoke-keycloak.sh`(`conformance/keycloak/smoke-check.mjs`), 12개 확인. 토큰에 `nbf`가 없고 `aud`가 배열이며 JWKS에 암호화 키가 함께 있어도 통과 |
| 실제 Auth0·Entra ID가 이 토큰 프로필(`typ: at+jwt`, 수명 900초 이하)을 발급하는지 | 확인 못함: 계정 없음 | 아래 제공자별 설정은 각 제품 문서 기준의 절차이며 실행해 보지 않았다 |

mock은 저장소 테스트 CA로 서명한 HTTPS 서버다. 서비스 바이너리가 쓰는 `reqwest` rustls 경로(redirect 거부, 크기 상한, timeout)를 같은 코드로 지나가지만, 운영 서비스 프로세스는 공개 CA만 신뢰하므로 서비스 전체를 mock IdP에 연결하는 end-to-end는 하지 않았다.

## 서비스가 요구하는 토큰 프로필

- 서명: RS256, 공개키는 JWKS의 RSA 키(2048~4096비트, `kid` 필수, 공개 지수는 3 이상 홀수).
- header: `typ` 정확히 `at+jwt`, `kid` 있음. `jku`·`x5u`·`x5c`·`crit`·`zip`·`cty`는 거부한다.
- claim: `iss`(설정의 issuer와 문자 그대로 일치, 끝 슬래시 포함), `aud`(설정의 audience. 문자열이거나 그 값을 포함한 배열), `sub`, `iat`, `exp`. `exp - iat`는 1~900초. `nbf`는 선택이다. 있으면 현재 시각 이하의 정수여야 하고 없어도 된다. 시계 여유(leeway)는 0이므로 서버와 IdP의 시계를 맞춘다.
- `nbf`를 요구하지 않는 이유: RFC 7519에서 선택 claim이고 RFC 9068의 필수 목록에도 없으며 Keycloak은 발급하지 않는다. 서비스는 `iat`를 필수로 보고 미래의 `iat`와 `iat` 기준 900초 상한을 막으므로 `nbf`가 없어도 토큰이 발급 전에 쓰일 수 없다. 요구하면 보안은 늘지 않고 표준 제공자 연동만 깨진다. 값이 있는 `nbf`는 그대로 강제한다.
- `sub`는 `aip service principal bind`로 actor에 연결된 값이어야 한다. 연결이 없으면 인증은 `WIRE.UNAUTHENTICATED`다.

## 연결 절차

1. IdP에서 API(리소스 서버)를 만들고 audience를 정한다. access token을 JWT(RS256)로 발급하게 하고 `typ`을 `at+jwt`로 설정한다. 최대 수명은 900초 이하로 둔다.
2. discovery 문서를 받는다: `curl -s https://<issuer>/.well-known/openid-configuration`. 다음 두 값을 옮긴다.
   - `issuer` → `auth.issuer` (한 글자도 바꾸지 않는다)
   - `jwks_uri` → `auth.jwks.url` (`kind: "https"`)
3. 설정 예:

   ```json
   "auth": {
     "issuer": "https://login.example.com/",
     "audience": "aip-api",
     "jwks": {"kind": "https", "url": "https://login.example.com/.well-known/jwks.json"}
   }
   ```

4. 서비스를 시작하기 전에 DB에서 사용자를 연결한다: `aip service principal --config service.json bind --subject <IdP의 sub> --actor <actor id>`.
5. 시작하면 서비스가 JWKS를 한 번 받아 검증한다. 실패하면 설정 오류의 원인 문장(`jwks.url에서 공개키 집합을 받지 못함` 등)이 나온다. 값은 로그에 남지 않는다.
6. 토큰 한 장으로 `POST /session`을 호출해 `principal.actorId`가 기대와 같은지 본다.

### 읽기 전용 OIDC readiness

서비스 설정·DB를 준비하지 않고 issuer discovery와 JWKS만 확인하려면 명시적으로 실행한다:

```sh
aip service idp-readiness --issuer 'https://<tenant>/<realm>'
```

Discovery endpoint를 따로 지정할 때는 비교할 issuer도 함께 지정한다:

```sh
aip service idp-readiness --discovery-url 'https://<tenant>/<realm>/.well-known/openid-configuration' --expected-issuer 'https://<tenant>/<realm>'
```

이 명령은 HTTPS 인증서, 응답 기한·크기, discovery의 issuer 일치, HTTPS `jwks_uri`, 공개 RSA 서명 키 집합을 확인한다. 설정이 비어 있으면 실패한다. 성공 시 discovery·issuer·TLS·JWKS 단계와 키 개수/알고리즘만 출력한다. URL 원문, 사용자 정보, query, token, key body는 출력하지 않는다. provider 자원이나 AIP 설정·DB는 변경하지 않는다.

## 제공자별 메모 (확인 못함: 계정 없음)

아래는 각 제품의 공개 문서를 바탕으로 한 확인 대상 목록이다. 실제 테넌트에서 토큰을 열어 `typ`·`iss`·`aud`·`exp - iat`를 확인한 뒤 쓴다.

- **Auth0**: API의 signing algorithm을 RS256, "JWT Access Token Profile"을 RFC 9068로 설정해야 `typ`이 `at+jwt`가 된다 `확인 필요`. issuer는 `https://<tenant>/`로 끝 슬래시가 붙는다. JWKS는 `https://<tenant>/.well-known/jwks.json`.
- **Keycloak**(26.2.5에서 실제 컨테이너로 확인): issuer는 `https://<host>/realms/<realm>`, JWKS는 `.../protocol/openid-connect/certs`다. 이 서비스는 https issuer만 받으므로 Keycloak을 TLS로 노출한다. 기본 access token은 header `typ`이 `JWT`라서 거부된다. 클라이언트의 **Advanced → Advanced settings**에서 "Use \"at+jwt\" as the access token header type"(속성 `access.token.header.type.rfc9068`)을 켜면 `at+jwt`가 된다. audience는 클라이언트에 *Audience* 유형의 protocol mapper를 추가해 *Included Custom Audience*에 API 이름을 넣는다. `aud`가 배열(`["aip-api","account"]`)로 나오는 것은 정상이다. 토큰에 `nbf`가 없는 것도 정상이다. 토큰 수명은 realm의 Access Token Lifespan을 900초 이하로 둔다. `sub`는 Keycloak 사용자 UUID이므로 `principal bind --subject <그 UUID>`로 연결한다. 스모크는 이 설정 그대로 12개 확인을 통과한다(`scripts/smoke-keycloak.sh`, 도커 필요).
- **Entra ID**: v2 토큰의 issuer와 audience 형식, `typ` 값이 위 프로필과 맞는지 `확인 필요`. 맞지 않으면 사이에 토큰을 다시 발급하는 token exchange 계층이 필요하다.

## 여러 IdP (`auth.issuers`)

한 서비스가 둘 이상의 외부 IdP 토큰을 받아야 하면(직원용 IdP와 파트너 IdP, 이전 IdP와 새 IdP를 함께 두는 이전 기간) `auth`는 그대로 두고 `auth.issuers`에 항목을 더한다. `auth` 자체는 "기본" 발급자이고 그대로 동작한다. 항목이 없으면 동작과 출력이 이전과 같다.

```json
"auth": {
  "issuer": "https://login.example.com/",
  "audience": "aip-api",
  "jwks": {"kind": "https", "url": "https://login.example.com/.well-known/jwks.json"},
  "issuers": [
    {"name": "staff", "issuer": "https://staff.example/realm", "audience": ["aip-api", "aip-staff"],
     "jwks": {"kind": "file", "path": "jwks-staff.json"}, "clock_skew_secs": 30}
  ]
}
```

| 키 | 기본 | 비고 |
|---|---|---|
| `name` | 필수 | `[a-z0-9_-]`, 1~32자, 항목끼리 겹치면 안 된다. `default`(기본 발급자의 이름), `accounts_session`, `accounts_cookie`, `api_key`는 쓸 수 없다. `principal bind --issuer`와 `api-key issue --issuer`, 이후 경로 정책이 이 이름으로 가리킨다 |
| `issuer` | 필수 | `auth.issuer`와 같은 형식(자격 증명·query·fragment 없는 https URL, 문자 그대로 비교). `auth.issuer`와 다른 항목의 값과 겹치면 안 된다 |
| `audience` | 필수 | 문자열 또는 8개 이하의 서로 다른 문자열 배열. 토큰의 `aud`가 이 중 하나를 포함해야 한다. 발급자마다 따로 정한다 |
| `jwks` | 필수 | `auth.jwks`와 같은 종류(`file`, `https`). 상대 경로는 설정 파일 기준이다 |
| `clock_skew_secs` | 0 | 0~300. 미래에 발급된(`iat`, `nbf`) 토큰을 이 초만큼 허용한다. 만료(`exp`)와 900초 수명 상한은 늘리지 않는다 |
| 최대 개수 | | `auth.issuers`는 16개까지 |

동작:

- **발급자로 고른다.** 서명을 검증하기 전에 토큰의 `iss`만 읽어 어느 발급자의 키 집합·audience·시계 여유로 검증할지 고른다. 고른 발급자가 서명, `iss`, `aud`, 수명을 다시 전부 확인한다. 같은 `kid`가 여러 발급자의 키 집합에 있어도 섞이지 않는다. 설정에 없는 `iss`는 기본 발급자의 검증기로 가서 단일 발급자 서비스와 똑같은 오류가 난다.
- **principal은 `(issuer, subject)`다.** 같은 `sub` 값이 두 발급자에서 오면 서로 다른 principal이고, 한쪽의 바인딩이 다른 쪽에 영향을 주지 않는다. 바인딩은 발급자를 지정한다: `aip service principal --config service.json bind --issuer staff --subject <sub> --actor <actor id>`. `--issuer`는 이름(`default` 포함) 또는 설정된 발급자의 정확한 URL이다. **`auth.issuers`가 있으면 `bind`와 `revoke`에서 `--issuer`를 생략할 수 없고**(`BAD_PRINCIPAL`), 항목이 없는 단일 발급자 서비스에서만 생략이 `auth.issuer`다. 생략이 조용히 기본 발급자를 뜻하면 엉뚱한 사람을 묶거나 끊기 때문이다. 모르는 값도 `BAD_PRINCIPAL`로 거부한다. `revoke`도 같다. `auth.issuers`가 있으면 `revoke`는 같은 actor에 묶인 **남은 principal**(`remainingPrincipalsOfActor`: 발급자 이름, subject, 활성 여부, 50개까지)을 함께 출력한다. 한 로그인을 끊은 것이 그 사람을 끊은 것이 아님을 운영자가 바로 본다.
- **한 사람이 여러 발급자로 로그인하는 경우** 운영자가 `bind`를 발급자마다 같은 `--actor`로 실행한다. 서비스는 이메일이나 `sub` 같은 값으로 두 principal을 자동으로 같은 사람이라고 판단하지 않는다(D-3). 한 actor에 principal이 여러 개 묶여도 서로의 토큰·정지·`min_iat`에는 영향이 없다.
- **auto-provisioning(`auth.provisioning`)은 기본 발급자에만 적용한다.** 추가 발급자는 운영자가 미리 `bind`한 principal만 해석한다. 바인딩이 없으면 `WIRE.UNAUTHENTICATED`다.
- **두 발급자가 같은 키 집합을 쓰면 시작하지 않는다.** `auth.jwks`와 `auth.issuers[].jwks`, 또는 항목끼리 같은 파일(`./`나 심볼릭 링크로 달리 적어도)·같은 URL을 가리키면 `AUTH_CONFIG`다. 키를 공유하면 한 발급자의 토큰을 다른 발급자의 이름으로도 검증할 수 있기 때문이다. 발급자마다 키 집합을 따로 둔다.
- **`accounts.issuer`와 다른 경로의 발급자 기본값.** `aip service oauth`의 `--issuer` 생략은 `auth.issuer`(`default`)이고 `accounts.issuer`를 따르지 않는다. 내장 계정 principal로 owner를 가리키려면 `--issuer`에 `accounts.issuer` 값을 준다. 스케줄·webhook·outbox·메시지 handler가 쓰는 서비스 principal의 발급자도 `auth.issuer`이며 `accounts.issuer`로 바뀌지 않는다. `principal bind --issuer default`로 묶는다.
- **MySQL `credentials`(로그인 세션) 모드에서는 `auth.issuers`를 쓸 수 없다.** 이 모드는 자기 로그인이 발급한 토큰(`sid`가 있고 세션이 살아 있는 것)만 받으므로 추가 발급자의 토큰은 인증될 수 없다. 그래서 두 설정을 함께 두면 시작과 `aip service preflight`가 `AUTH_CONFIG`로 거부한다. 이 모드의 내장 로그인 토큰은 `auth.issuer`의 것이라 credential 종류가 `default`이고(`accounts_session`·`api_key`는 PostgreSQL `accounts`의 종류다), `route_policies`도 `default`만 쓸 수 있다. 외부 IdP 여러 개가 필요하면 `credentials` 없이 `auth.issuers`를 쓰거나 PostgreSQL adapter를 쓴다.
- **시작할 때 모든 발급자의 키 집합을 한 번 읽는다.** 하나라도 읽지 못하면 서비스가 시작하지 않는다(기본 발급자와 같다). 실행 중에는 발급자별로 캐시와 갱신 잠금이 따로라서 한 IdP의 장애가 다른 IdP의 토큰 검증을 막지 않는다.
- **키 회전과 장애 대응**은 위 절차를 발급자마다 그대로 적용한다.

## 경로별 credential 정책 (`auth.route_policies`)

어떤 종류의 credential이 어떤 경로를 부를 수 있는지 좁힌다. 기본은 없음이고, 정책이 없는 경로는 이전과 똑같이 동작한다. 정책은 **좁히기만** 한다. 정책이 허용한 credential도 같은 principal, 같은 actor, 같은 `rows read when`·`allow` 규칙을 그대로 거친다. 정책이 권한을 더해 주는 일은 없다.

```json
"auth": {
  "issuer": "https://login.example.com/", "audience": "aip-api", "jwks": {"kind": "https", "url": "https://login.example.com/jwks"},
  "issuers": [{"name": "partner", "issuer": "https://partner.example", "audience": "aip-api", "jwks": {"kind": "file", "path": "jwks-partner.json"}}],
  "route_policies": [
    {"name": "writes", "routes": ["write"], "credentials": ["default", "api_key"]},
    {"name": "secrets", "routes": ["read"], "actions": ["Secret"], "credentials": ["default"], "anonymous": false},
    {"name": "jobs", "routes": ["operation", "managed"], "actions": ["chargeCard"], "credentials": ["default", "accounts_session"]}
  ]
}
```

| 키 | 기본 | 비고 |
|---|---|---|
| `name` | 필수 | `[a-z0-9_-]`, 1~32자, 정책끼리 겹치면 안 된다 |
| `routes` | 필수 | route class: `read`, `write`(`/apply`, `/status`, REST 별칭의 쓰기), `session`, `extension`, `operation`, `managed`(`/jobs/*`, `/events/read|head`, `/files/*`, `/oauth/*`), `objects`, `messages`, `rag`, `realtime`(SSE·WebSocket), `static`, `managed-files`, `other`. `rate_policies`와 같은 이름이다 |
| `actions` | 없음 | 없으면 그 route의 모든 요청. 있으면 그 action을 수행하는 요청만: 읽기 resource(`Note`)·집계, 전이(`Note.close`), `Res.$create`·`$compose`·`$upsert`, extension·operation 이름. `/jobs/enqueue`는 enqueue하는 operation 이름이다. 원자 묶음은 단계마다 센다 |
| `credentials` | 없음 | 허용하는 credential 종류. 없으면 모든 종류(인증만 요구한다) |
| `anonymous` | `false` | credential 없는 요청의 통과 여부. `credentials` 없이 `true`는 아무것도 좁히지 못하므로 시작할 때 거부한다 |

credential 종류는 **검증된 세션이 어떻게 인증됐는가**의 이름이다.

| 종류 | 뜻 |
|---|---|
| `default` | `auth.issuer`의 외부 IdP JWT |
| `<auth.issuers[].name>` | 그 발급자의 외부 IdP JWT |
| `accounts_session` | 내장 계정의 access token (토큰 모드) |
| `accounts_cookie` | 내장 계정의 서버 세션 쿠키 (쿠키 모드. `Authorization: Bearer aips_...`도 같은 종류) |
| `api_key` | API key. key가 묶인 principal의 발급자와 상관없이 `api_key`다 |

`accounts.issuer` 없이 내장 계정이 `auth.issuer`를 공유할 때도 내장 토큰은 `accounts_session`, 같은 발급자의 외부 토큰은 `default`로 갈라진다.

규칙:

- **여러 정책이 한 요청에 걸리면 전부 허용해야 한다(AND).** 양립 불가능한 두 정책은 아무도 통과시키지 않는다. 열리는 쪽이 아니라 닫히는 쪽으로 틀린다.
- **거절은 기존의 `WIRE.UNAUTHENTICATED`("토큰 검증 실패") 하나다.** credential이 없어서인지 종류가 틀려서인지, 어떤 종류가 허용되는지는 응답에 없다. 서버 로그의 `cause`는 `auth.credential_not_allowed`이고 `developer_diagnostics`에서만 응답에도 붙는다. 정책 거절은 브라우저 쿠키를 지우지 않는다(세션 자체는 유효하다).
- **검증되지 않는 토큰은 정책 이전에 거절된다.** 정책이 `anonymous: true`여도 나쁜 토큰이 익명으로 낮아지지는 않는다.
- **시작할 때 검사한다.** 모르는 route class, 형식 오류, 중복 이름, 그리고 이 설정에서 존재할 수 없는 종류(`credentials`에 없는 발급자 이름, 켜지지 않은 `accounts_session`·`accounts_cookie`·`api_key`, 내장 계정 토큰만 검증하는 `auth.issuers` 항목)를 `AUTH_CONFIG`로 거부한다. `aip service preflight`도 같은 문구를 낸다. 아무도 통과시키지 못하는 정책이 조용히 운영에 들어가지 않게 하기 위해서다.
- **적용 범위**: HTTP `/read`·`/apply`·`/extension`·`/operation`, REST 별칭(정규화된 `/apply`·`/read`와 같은 정책), `/jobs/*`, `/events/*`, SSE 열기, 정적·managed 파일 mount, 원시 object 전송, WebSocket(브라우저 소켓은 첫 프레임의 토큰 검증 뒤), 그리고 열린 연결을 다시 확인할 때 credential 종류가 달라졌으면 같은 principal로 보지 않는다.

`actions`가 세는 이름(요청 하나가 여러 이름을 낼 수 있고, 정책이 하나라도 걸리면 AND로 모두 허용해야 한다):

- 읽기는 resource 이름이다. **집계 읽기 `Res.name`은 `Res.name`과 `Res` 둘로 센다.** 그래서 `actions: ["Secret"]`은 `Secret`의 집계 읽기까지 막는다(fail-closed). 집계 하나만 좁히려면 `Secret.total`만 적는다.
- `$compose` 요청은 `Res.$compose`에 더해 **단계마다** 전이 단계는 `Res.<전이>`, create 단계는 `<Target>.$create`로 센다. 원자 묶음 안의 compose도 같다. 그래서 `Note.close`나 `Note.$create`를 막은 정책을 compose로 돌아갈 수 없다.
- `/operation/stream`은 `body.operation`을 센다(`/operation`, `/jobs/enqueue`와 같다). route class는 `operation`이다.
- 정의에 없는 이름은 시작할 때 `AUTH_CONFIG`다(오타로 경로가 조용히 열려 있는 일을 막는다). `actions`는 `read`, `write`, `extension`, `operation`, `managed` route에만 쓸 수 있고 다른 route class에 적으면 같은 오류다.
- **credential 종류 판정은 인증 직후, tenant 조회·`/session` 자동 provisioning·요청 본문과 계약 검증보다 앞선다.** 허용되지 않는 종류는 그 요청에서 principal 행도 tenant 조회도 본문 오류 메시지도 보지 못한다. `/session` 경로에 `default`를 허용하지 않는 정책이 있으면 자동 provisioning 없이 기존 principal만 확인한다. REST 별칭은 경로에 묶인 본문이 네이티브 모양이 된 뒤 action을 본다(route 수준 정책은 그 전에 적용된다).

한계(모두 의도한 범위이며 지원한다고 말하지 않는다):

- **정책이 닿지 않는 경로.** `/auth/*` 자격 증명 경로(가입·로그인·재발급·로그아웃. 이 경로는 토큰을 받는 쪽이 아니라 주는 쪽이다), 외부 webhook(서명으로 인증), `/metrics`, health, 쿠키 없는 브라우저 WebSocket의 **route 수준** 판정(첫 프레임의 토큰이 검증된 뒤에만 정책이 걸린다)은 대상이 아니다. Socket.IO 경로는 route class가 `other`로 분류되지만 정책은 `realtime`만 적용된다. `/status`와 `/jobs/status|result`는 route 수준(`write`, `managed`)만 걸리고 action 이름으로는 좁힐 수 없다.
- **중첩 관계 읽기.** 읽기의 action은 **루트 resource** 하나다. 관계를 따라 닿는 다른 resource(`include`·중첩 select)는 별도 action으로 세지 않는다. 다른 resource를 좁히려면 그 resource 자체를 읽는 `rows read when`·`allow`로 막고, 정책은 루트 기준임을 전제로 쓴다.

- 정책은 자기가 적은 route class에만 걸린다. `/read`의 `actions` 정책은 같은 resource를 **쿼리와 함께 구독하는** `realtime` 경로를 덮지 않는다. 막으려면 `realtime` route 자체에 정책을 건다.
- 이미 큐에 들어간 job은 실행할 때 정책을 다시 보지 않는다. enqueue 요청 때의 credential 종류는 job의 principal grant에 저장되지 않는다. 큐에 넣는 요청은 위처럼 막을 수 있다.
- 외부 webhook은 서명으로 인증하는 별도 경로이고 정책의 대상이 아니다.
- 정책은 인증 경계이지 데이터 접근 규칙이 아니다. 어떤 행을 누가 보는지는 여전히 `rows read when`이 정한다.

## 서명 키 회전

서비스는 JWKS를 60초 TTL로 캐시한다. 캐시에 없는 `kid`의 토큰이 오면 5초에 한 번까지 즉시 갱신을 시도한다.

1. 새 키를 JWKS에 **먼저 추가**하고 아직 그 키로 서명하지 않는다. 최소 1분(캐시 TTL) 기다린다.
2. IdP가 새 키로 서명하기 시작한다.
3. 이전 키로 서명한 토큰이 모두 만료될 때까지(최대 900초) 이전 키를 JWKS에 남긴다. 그 뒤에 제거한다.
4. `kid`를 재사용하지 않는다. 같은 `kid`에 다른 키를 넣으면 서비스는 TTL이 끝날 때까지 캐시된 옛 키로 검증해 새 토큰을 거부한다.

JWKS 요청이 실패하면(회전 중이든 IdP 장애든) 캐시에 없는 `kid`의 토큰은 5초 동안 `UNAVAILABLE`이다. 이미 캐시된 키의 토큰은 영향을 받지 않고, TTL(60초)이 지난 뒤에도 IdP가 응답하지 않으면 마지막으로 받은 키 집합을 최대 5분까지 계속 사용한다(감사 문서 O-06). 키를 폐기했는데 IdP가 응답하지 않는 상황에서는 그 키가 최대 5분 더 통할 수 있다.

## 장애 대응

| 증상 | 확인 |
|---|---|
| 모든 요청이 `WIRE.UNAUTHENTICATED` | `iss`가 설정과 한 글자라도 다른지(끝 슬래시), `typ`, `aud`, 시계 오차, `sub`의 principal 연결 |
| 특정 시점부터 일부 사용자만 `WIRE.UNAUTHENTICATED` | 회전으로 `kid`가 바뀌었는데 JWKS에 새 키가 없는지 |
| `UNAVAILABLE` | 서버에서 JWKS URL 도달 여부, IdP 인증서, 응답 크기(256KiB), 키 개수(32개) |
