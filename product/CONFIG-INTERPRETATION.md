# 서비스 설정 해석 규칙

`aip service` 설정 파일(`service.json`)의 모든 키는 같은 규칙으로 읽는다. 이 문서는 그 규칙과 키별 표다. 표는 코드의 기계 판독 registry(`crates/aip-service/src/effective_config/interpretation.rs`)에서 만들며, registry와 이 표가 다르면 시험이 실패한다. registry는 현재 동작을 그대로 적은 것이고 설정을 읽는 방식을 바꾸지 않는다.

## 규칙

### 생략, 명시한 값, `null`

| 상태 | 의미 |
| --- | --- |
| 생략 | 키가 없다. 표의 `생략` 열이 뜻을 정한다. `default`는 적힌 기본값이 적용된다. `off`는 그 섹션이 켜는 기능이 꺼진 채로 남는다. `unset`은 값도 제한도 없다. `empty`는 빈 목록이다. `required`는 반드시 적어야 하며 없으면 설정을 읽을 때 거부한다 |
| 명시한 값 | 적은 값이 쓰인다. 범위를 벗어나면 설정을 읽거나 서버를 구성할 때 거부한다 |
| 명시한 `null` | 표의 `null` 열이 뜻을 정한다. `refused`는 형식 오류로 거부한다. `same-as-omitted`는 받아들이고 생략과 완전히 같다. `disables-default`는 받아들이되 생략과 다르다. 기본으로 켜진 보호를 끈다 |

`null`이 생략과 다르게 동작하는 키는 지금 `rate_limit` 하나뿐이다. 생략하거나 `{}`로 쓰면 principal·경로 분류별 분당 600회 제한이 켜지고, `"rate_limit": null`이면 제한이 꺼진다. 이 동작은 유지한다. 대신 꺼졌다는 사실을 아래처럼 반드시 보고한다. `socketio: null`, `limits: null`, `job_pools: null`, `retention.events_days: null` 같은 나머지 `null`은 모두 생략과 같다.

### 병합

| 규칙 | 의미 |
| --- | --- |
| `leaf` | 값 하나다. 적으면 기본값을 대체한다 |
| `per-key` | 객체다. 적지 않은 키는 기본값을 그대로 쓰고, 적은 키만 바꾼다(부분 변경). 예: `"rate_limit":{"limit":1200}`은 `window_ms`를 기본값 60000으로 둔다. 생략과 `{}`는 같다 |
| `replace` | 목록이나 이름 map이다. 적으면 통째로 대체하며 원소 단위로 합치지 않는다(`allowed_origins`, `job_pools`, 모든 `[]` 목록) |
| `variant` | `kind`가 변형 하나를 고르고 그 변형의 키만 쓸 수 있다(`objects`, `auth.jwks`, `encryption` 등) |

목록 원소는 위치로만 가리킨다(`workers.integrations[1]`). 이름으로 병합하지 않는다.

### 안전장치

- **하한(`하한:`)**: 어떤 설정으로도 풀 수 없다. 시도하면 설정을 읽을 때나 서버를 구성할 때 거부한다. 예: `listen`은 loopback 주소만, `auth.issuer`는 https만, `workers.isolation`에는 격리를 끄는 값이 없다.
- **안전 기본값 해제(`안전 기본값 해제(...)`)**: 기본으로 켜진 보호를 명시한 설정이 끌 수 있다. 기존 설정 파일이 깨지지 않도록 허용하지만 조용히 넘어가지 않는다. 표의 괄호는 끄는 명시 설정이다(`explicit-null`, `explicit-true`, `explicit-false`). 현재 항목은 `rate_limit: null`, `auth.provisioning.require_email_verified: false`, `credentials.cookie_secure: false`, `developer_diagnostics: true`, SSRF·전송 보호를 푸는 `allow_loopback`, `allow_private_networks`, `allow_insecure_transport`, 내장 계정(`accounts`)의 `session.cookie.secure: false`, `session.cookie.insecure_loopback_test: true`, `session.cookie.same_site: "None"`, `api_keys.enabled: true`다. `accounts.signup: "open"`은 누구나 가입하게 하는 제품 선택이므로 안전 기본값 해제로 보고하지 않고 표의 범위 열에 그 사실만 적는다.

## 효과 설정 출력

실제로 적용되는 설정과 출처는 `aip service preflight FILE --config service.json`의 `effectiveConfig`에 있다([INFRASTRUCTURE.md](INFRASTRUCTURE.md#배포-전-사전-검사-aip-service-preflight)). 값 자체의 출처는 기존 `fields`, `sections`, `derived`의 `source`(`default`, `explicit`, `explicit-null`, `derived`)이고 그대로다. 같은 출력의 `interpretation`(`aip-config-interpretation/1`)이 위 규칙을 키마다 덧붙인다.

```json
"interpretation": {
  "keys": {
    "rate_limit": {"given":"null", "valueSource":"override", "omitted":"default",
                   "default":"{\"limit\":600,\"window_ms\":60000}", "null":"disables-default",
                   "merge":"per-key", "safetyDefaultDisabled":true}
  },
  "derived": {"job_slots": {"valueSource":"derived", "inputs":["limits.jobs","job_pools"]}},
  "safetyDefaultsDisabled": [
    {"key":"rate_limit", "at":"rate_limit", "how":"explicit-null",
     "status":"safe default disabled", "meaning":"요청 속도 제한(limiter)이 꺼짐"}
  ]
}
```

- `keys`: 최상위 키는 항상, 중첩 키는 설정 파일이 적은 경우에만 나온다(생략한 중첩 키의 기본값은 `fields`에 `source:"default"`로 이미 있다).
  - `given`: `omitted`, `value`, `null`.
  - `valueSource`: 생략이면 `default`, 적었으면 `override`.
  - `omitted`, `null`, `merge`: 위 규칙의 이름.
  - `safetyDefaultDisabled`: 기본 보호를 끄는 설정이면 `true`.
- `derived`: 설정이 아니라 다른 키에서 계산되는 값(`derived.*`)과 그 입력 키.
- `safetyDefaultsDisabled`: 꺼진 안전 기본값 전부. `at`은 목록 위치를 포함한 실제 위치다. 모든 값은 registry에 고정된 문구와 키 이름이며, 설정 값·경로·비밀·임의의 이름은 복사하지 않는다.

`config-diff`는 기존 섹션만 비교하므로 이 객체가 추가되어도 diff 결과는 같다.

## 새 키를 추가할 때

`interpretation.rs`의 `ENTRIES`에 항목 하나를 넣는다(목록 원소의 단순 키는 그 원소 항목의 `keys`에 이름만 넣어도 된다. `!`는 필수, `?`는 `null` 허용). 넣지 않으면 `completeness` 시험이 serde가 알려 주는 키 목록과 비교해 실패한다. 항목이 실제 동작과 다르면 `documented_behaviour_matches_serde`와 `frozen_names_match_serde`가 실패한다. 마지막으로 `AIP_BLESS_CONFIG_LAW=1 cargo test -p aip-service --lib documentation_matches_registry`로 아래 표를 다시 만든다. 새 섹션(예: 계정 설정)은 섹션 항목과 키 항목 묶음을 한 번에 추가하면 된다.

## 키별 표

`생략`의 `default`, `null`, `병합`은 위 규칙의 이름이다. `이름만 고정한 하위 키`는 자기 항목이 없는 직접 하위 키이며 `!`는 필수, `?`는 `null` 허용이다. 표시가 없는 키는 선택이고 기능 문서에 적힌 기본값을 쓰며 `null`은 거부한다.

<!-- BEGIN GENERATED: config-interpretation-table -->
| 키 | 생략 | `null` | 병합 | 범위 | 안전장치 | 이름만 고정한 하위 키 |
| --- | --- | --- | --- | --- | --- | --- |
| `schema` | required | refused | leaf |  |  |  |
| `external_mapping` | unset | same-as-omitted | leaf |  |  |  |
| `database_url_env` | default `"AIP_DATABASE_URL"` | refused | leaf | environment variable name, not a URL |  |  |
| `migrate_database_url_env` | unset | same-as-omitted | leaf | environment variable name, not a URL |  |  |
| `database_adapter` | unset | same-as-omitted | leaf | postgres, mysql or mariadb |  |  |
| `database_adapter_env` | unset | same-as-omitted | leaf | environment variable name |  |  |
| `db_pool` | default `every key at its default` | refused | per-key |  |  |  |
| `listen` | default `127.0.0.1:8080` | refused | leaf |  | 하한: loopback address only; TLS terminates at a reverse proxy in front |  |
| `wire` | default `decimal` | refused | leaf | safe or decimal |  |  |
| `auth` | required | refused | per-key |  |  |  |
| `allowed_origins` | empty | refused | replace |  | 하한: normalized https origins or local http origins; no path, trailing slash or wildcard |  |
| `developer_diagnostics` | default `false` | refused | leaf |  | 안전 기본값 해제(explicit-true): 실패 응답이 원인과 상세를 함께 돌려줌(개발 전용) |  |
| `workers` | off | same-as-omitted | per-key |  |  | `directory!` `language!` |
| `static_mounts` | empty | refused | replace |  |  |  |
| `file_mounts` | empty | refused | replace |  |  |  |
| `rest_routes` | empty | refused | replace |  |  |  |
| `objects` | off | same-as-omitted | variant |  |  |  |
| `realtime` | default `every key at its default` | refused | per-key |  |  |  |
| `socketio` | off | same-as-omitted | per-key |  |  |  |
| `messaging` | default `every key at its default` | refused | per-key |  |  |  |
| `broker` | off | same-as-omitted | per-key |  |  |  |
| `rate_limit` | default `{"limit":600,"window_ms":60000}` | disables-default | per-key |  | 안전 기본값 해제(explicit-null): 요청 속도 제한(limiter)이 꺼짐 |  |
| `secrets` | off | same-as-omitted | per-key |  |  |  |
| `rate_policies` | empty | refused | replace |  |  |  |
| `limits` | off | same-as-omitted | per-key |  |  |  |
| `job_pools` | unset | same-as-omitted | replace | each cap 1..=32, sum at most 32 |  |  |
| `object_transfer_lifetime_ms` | default `900000` | refused | leaf |  |  |  |
| `database_ca_file` | unset | same-as-omitted | leaf |  |  |  |
| `rag` | off | same-as-omitted | per-key |  |  |  |
| `encryption` | off | same-as-omitted | variant |  |  |  |
| `encryption_index` | off | same-as-omitted | per-key |  |  | `key!` `next?` |
| `schedules` | empty | refused | replace |  |  |  |
| `webhooks` | empty | refused | replace |  |  |  |
| `outbox_handlers` | empty | refused | replace |  |  |  |
| `job_policies` | empty | refused | replace |  |  |  |
| `file_policies` | empty | refused | replace |  |  |  |
| `multipart_file_ingress` | default `false` | refused | leaf | requires workers.enable_file_uploads |  |  |
| `file_scan` | off | same-as-omitted | per-key |  |  | `buckets!` `poll_ms?` `batch?` `lease_seconds?` `max_pending_seconds?` |
| `user_oauth` | off | same-as-omitted | per-key |  |  | `encryption_key_env!` `key_id` `key_version` |
| `message_handlers` | empty | refused | replace |  |  |  |
| `metrics` | off | same-as-omitted | per-key |  |  | `token_env!` |
| `credentials` | off | same-as-omitted | per-key |  |  | `resource!` `secret_column!` `identifier_field!` `name_field!` `role_field!` `active_field!` `default_role!` `verify_operation!` `hash_operation!` `signing_key_file!` `kid!` |
| `accounts` | off | same-as-omitted | per-key |  |  | `actor!` `signing_key_file` `kid` `issuer` |
| `otlp` | off | same-as-omitted | per-key |  |  | `endpoint!` `timeout_ms` |
| `retention` | default `every key at its default` | refused | per-key |  |  |  |
| `privacy` | off | same-as-omitted | per-key |  |  |  |
| `tenancy` | off | same-as-omitted | per-key |  |  | `root!` `scoped!` `global` |
| `rollout` | off | same-as-omitted | per-key |  |  |  |
| `compatibility` | off | same-as-omitted | per-key |  |  | `manifest!` |
| `db_pool.max_size` | default `16` | refused | leaf | 1..=1024 |  |  |
| `db_pool.acquire_timeout_ms` | default `2000` | refused | leaf | 1..=30000 |  |  |
| `db_pool.idle_timeout_ms` | default `60000` | refused | leaf | 1..=3600000 |  |  |
| `limits.connections` | default `64` | refused | leaf | 1..=1024 |  |  |
| `limits.workers` | default `4` | refused | leaf | 1..=32 |  |  |
| `limits.jobs` | default `2` | refused | leaf | 1..=32 |  |  |
| `limits.job_calls` | default `64` | refused | leaf | 1..=2000 |  |  |
| `limits.write_calls` | default `20` | refused | leaf | 1..=200 |  |  |
| `limits.jobs_retained` | default `10000` | refused | leaf | 1..=10000000 |  |  |
| `limits.uploads` | default `4` | refused | leaf | 1..=32 |  |  |
| `limits.per_principal_realtime` | default `4` | refused | leaf | at least 1 |  |  |
| `limits.per_principal_workers` | default `2` | refused | leaf | at least 1 |  |  |
| `limits.per_principal_uploads` | default `2` | refused | leaf | at least 1 |  |  |
| `limits.shutdown_grace_ms` | default `15000` | refused | leaf | 0..=300000 |  |  |
| `realtime.enabled` | default `true` | refused | leaf |  |  |  |
| `realtime.max_connections` | default `32` | refused | leaf | 1..=1024 |  |  |
| `realtime.max_lifetime_ms` | default `900000` | refused | leaf | 1..=86400000 |  |  |
| `realtime.heartbeat_ms` | default `15000` | refused | leaf | at least 1; not below poll_ms |  |  |
| `realtime.poll_ms` | default `250` | refused | leaf | at least 1; not above heartbeat_ms |  |  |
| `realtime.query_poll_ms` | default `5000` | refused | leaf | 1..=3600000 |  |  |
| `socketio.enabled` | default `true` | refused | leaf |  |  |  |
| `socketio.max_packet_bytes` | default `524288` | refused | leaf | 1024..=8388608 |  |  |
| `socketio.ping_interval_ms` | default `25000` | refused | leaf | 1000..=600000 |  |  |
| `socketio.ping_timeout_ms` | default `20000` | refused | leaf | 1000..=600000 |  |  |
| `socketio.connect_timeout_ms` | default `5000` | refused | leaf | 1000..=60000 |  |  |
| `socketio.max_lifetime_ms` | default `21600000` | refused | leaf | 1000..=86400000 |  |  |
| `messaging.enabled` | default `false` | refused | leaf |  |  |  |
| `messaging.client_publish` | default `false` | refused | leaf |  |  |  |
| `messaging.client_consume` | default `false` | refused | leaf |  |  |  |
| `rate_limit.limit` | default `600` | refused | leaf | 1..=1000000 |  |  |
| `rate_limit.window_ms` | default `60000` | refused | leaf | 100..=86400000 |  |  |
| `retention.outbox_dispatched_days` | default `30` | refused | leaf | 1..=3650 |  |  |
| `retention.outbox_unhandled_days` | unset | same-as-omitted | leaf | 1..=3650 |  |  |
| `retention.events_days` | unset | same-as-omitted | leaf | 1..=3650 |  |  |
| `auth.issuer` | required | refused | leaf |  | 하한: https URL without credentials, query or fragment |  |
| `auth.audience` | required | refused | leaf | 1..=256 |  |  |
| `auth.jwks` | required | refused | variant |  | 하한: a remote key set must be an https URL without credentials |  |
| `auth.jwks<file>` | n/a | refused | per-key |  |  | `path!` |
| `auth.jwks<https>` | n/a | refused | per-key |  |  | `url!` |
| `auth.issuers` | empty | refused | replace | at most 16; names and issuer values unique and different from auth.issuer |  |  |
| `auth.issuers[]` | n/a | refused | per-key |  |  | `name!` `issuer!` `audience!` |
| `auth.issuers[].jwks` | required | refused | variant |  | 하한: a remote key set must be an https URL without credentials |  |
| `auth.issuers[].jwks<file>` | n/a | refused | per-key |  |  | `path!` |
| `auth.issuers[].jwks<https>` | n/a | refused | per-key |  |  | `url!` |
| `auth.issuers[].clock_skew_secs` | default `0` | refused | leaf | 0..=300 |  |  |
| `auth.route_policies` | empty | refused | replace | at most 32; policies that cover one request must all allow its credential |  |  |
| `auth.route_policies[]` | n/a | refused | per-key |  |  | `name!` `routes!` `actions` `credentials` `anonymous` |
| `auth.provisioning` | default `every key at its default` | refused | per-key |  |  |  |
| `auth.provisioning.enabled` | default `false` | refused | leaf |  |  |  |
| `auth.provisioning.actor_resource` | default `"User"` | refused | leaf |  |  |  |
| `auth.provisioning.username_claim` | default `"preferred_username"` | refused | leaf |  |  |  |
| `auth.provisioning.email_claim` | default `"email"` | refused | leaf |  |  |  |
| `auth.provisioning.require_email_verified` | default `true` | refused | leaf |  | 안전 기본값 해제(explicit-false): 검증되지 않은 이메일로도 계정이 자동 생성됨 |  |
| `auth.provisioning.fixed_defaults` | default `every key at its default` | refused | per-key |  |  |  |
| `auth.provisioning.fixed_defaults.primary_group_name` | default `"Member"` | refused | leaf |  |  |  |
| `auth.provisioning.fixed_defaults.activated` | default `true` | refused | leaf |  |  |  |
| `credentials.false_fields` | empty | refused | replace |  |  |  |
| `credentials.time_fields` | empty | refused | replace |  |  |  |
| `credentials.access_ttl_secs` | default `600` | refused | leaf | 1..=900 |  |  |
| `credentials.refresh_idle_days` | default `7` | refused | leaf | at least 1; not above refresh_absolute_days |  |  |
| `credentials.refresh_absolute_days` | default `30` | refused | leaf | at least refresh_idle_days; must fit in seconds |  |  |
| `credentials.cookie_name` | default `"refresh_token"` | refused | leaf | ASCII letters, digits, _ and - |  |  |
| `credentials.cookie_path` | default `"/auth"` | refused | leaf | starts with /, no control characters, ; or space |  |  |
| `credentials.cookie_secure` | default `true` | refused | leaf |  | 안전 기본값 해제(explicit-false): refresh cookie에 Secure 속성이 붙지 않음 |  |
| `credentials.cookie_same_site` | default `"None"` | refused | leaf | None, Lax or Strict; None requires cookie_secure |  |  |
| `credentials.password_min_chars` | default `8` | refused | leaf | at least 1 |  |  |
| `credentials.password_max_chars` | default `128` | refused | leaf | at least password_min_chars |  |  |
| `credentials.name_min_chars` | default `2` | refused | leaf | at least 1 |  |  |
| `credentials.name_max_chars` | default `10` | refused | leaf | at least name_min_chars |  |  |
| `credentials.favorites` | off | same-as-omitted | per-key |  |  | `resource!` `user_field!` `value_field!` `time_fields` `min` |
| `credentials.mail` | off | same-as-omitted | per-key |  |  | `integration!` `verified_field!` `updated_field?` |
| `credentials.mail.code_ttl_secs` | default `300` | refused | leaf | at least 1 |  |  |
| `credentials.mail.reset_ttl_secs` | default `600` | refused | leaf | at least 1 |  |  |
| `credentials.mail.max_attempts` | default `5` | refused | leaf | at least 1 |  |  |
| `accounts.default_role` | unset | same-as-omitted | leaf | requires accounts.actor_fields.role, and the reverse |  |  |
| `accounts.signup` | default `"closed"` | refused | leaf | open or closed; open lets anyone register an account and is a deliberate product choice, not a safety downgrade, so it is not reported as one |  |  |
| `accounts.actor_fields` | default `every key at its default` | refused | per-key |  |  | `email?` `display_name?` `role?` `email_verified?` |
| `accounts.password` | default `every key at its default` | refused | per-key |  | 하한: min_chars is at least 8 |  |
| `accounts.password.min_chars` | default `8` | refused | leaf | at least 8 |  |  |
| `accounts.password.max_chars` | default `128` | refused | leaf | at least min_chars, at most 1024 |  |  |
| `accounts.name` | default `every key at its default` | refused | per-key |  |  |  |
| `accounts.name.min_chars` | default `2` | refused | leaf | at least 1 |  |  |
| `accounts.name.max_chars` | default `50` | refused | leaf | at least min_chars, at most 200 |  |  |
| `accounts.session` | default `every key at its default` | refused | per-key |  |  |  |
| `accounts.session.mode` | default `"token"` | refused | leaf | token or cookie; cookie is an explicit opt-in to an opaque server-session cookie that authenticates service requests directly, and then signing_key_file, kid and access_ttl_secs must be absent (no access token is issued) |  |  |
| `accounts.session.access_ttl_secs` | default `900` | refused | leaf | 1 to 900; token mode only, refused in cookie mode |  |  |
| `accounts.session.refresh_idle_secs` | default `604800` | refused | leaf | at least 60; not above refresh_absolute_secs |  |  |
| `accounts.session.refresh_absolute_secs` | default `2592000` | refused | leaf | at least refresh_idle_secs, at most 365 days |  |  |
| `accounts.session.cookie` | default `every key at its default` | refused | per-key |  |  |  |
| `accounts.session.cookie.name` | default `"refresh_token"` | refused | leaf | default __Host-aip_session in cookie mode (aip_session when secure is off); ASCII letters, digits, _ and - |  |  |
| `accounts.session.cookie.path` | default `"/auth"` | refused | leaf | default / in cookie mode, where nothing else is accepted; starts with /, no control characters, ; or space |  |  |
| `accounts.session.cookie.secure` | default `true` | refused | leaf | false is accepted only together with insecure_loopback_test | 안전 기본값 해제(explicit-false): refresh cookie에 Secure 속성이 붙지 않음(loopback 시험 전용) |  |
| `accounts.session.cookie.insecure_loopback_test` | default `false` | refused | leaf | only meaningful with secure=false | 안전 기본값 해제(explicit-true): Secure 없는 cookie를 허용하는 loopback 시험 표시가 켜짐 |  |
| `accounts.session.cookie.same_site` | default `"Lax"` | refused | leaf | None, Lax or Strict; None requires secure | 안전 기본값 해제(explicit-value): SameSite=None: 기본 Lax보다 cross-site 전송 제한이 느슨함(Secure 필요) |  |
| `accounts.mail` | off | same-as-omitted | per-key |  |  | `integration!` `code_ttl_secs` `reset_ttl_secs` `max_attempts` `resend_interval_secs` `recovery_max_failures` `recovery_window_secs` |
| `accounts.api_keys` | default `every key at its default` | refused | per-key |  |  |  |
| `accounts.api_keys.enabled` | default `false` | refused | leaf |  | 안전 기본값 해제(explicit-true): API key bearer 인증이 켜짐(기본은 꺼짐) |  |
| `accounts.api_keys.max_lifetime_days` | default `365` | refused | leaf | 1..=3650 |  |  |
| `accounts.login_lockout` | default `every key at its default` | refused | per-key |  |  |  |
| `accounts.login_lockout.max_failures` | default `10` | refused | leaf | 1..=1000 |  |  |
| `accounts.login_lockout.lock_secs` | default `300` | refused | leaf | 1..=86400 |  |  |
| `accounts.rate_limit` | default `every key at its default` | refused | per-key |  |  |  |
| `accounts.rate_limit.global_per_minute` | default `600` | refused | leaf | 1..=1000000 |  |  |
| `accounts.rate_limit.per_email_per_minute` | default `10` | refused | leaf | 1..=10000 |  |  |
| `workers.enable_writes` | default `false` | refused | leaf |  |  |  |
| `workers.enable_file_uploads` | default `false` | refused | leaf |  |  |  |
| `workers.integrations` | empty | refused | replace |  |  |  |
| `workers.integrations[]` | n/a | refused | per-key |  |  | `name!` `url!` `method!` `timeout_ms!` `max_request_bytes!` `max_response_bytes!` `query_params` `dns_refresh_seconds` `user_oauth?` |
| `workers.integrations[].secret_header_env` | off | same-as-omitted | per-key |  |  | `name!` `env!` |
| `workers.integrations[].secret_query_env` | off | same-as-omitted | per-key |  |  | `name!` `env!` |
| `workers.integrations[].allow_loopback` | default `false` | refused | leaf |  | 안전 기본값 해제(explicit-true): loopback 주소로의 outbound 연결 제한이 풀림 |  |
| `workers.integrations[].allow_private_networks` | default `false` | refused | leaf |  | 안전 기본값 해제(explicit-true): 사설망 주소로의 outbound 연결 제한이 풀림 |  |
| `workers.integrations[].circuit_breaker` | off | same-as-omitted | per-key |  |  | `failure_threshold!` `open_ms!` |
| `workers.integrations[].rate_limit` | off | same-as-omitted | per-key |  |  | `limit!` `window_ms!` `burst?` `burst_window_ms?` |
| `workers.integrations[].principal_rate_limit` | off | same-as-omitted | per-key |  |  | `limit!` `window_ms!` `burst?` `burst_window_ms?` |
| `workers.integrations[].retry` | off | refused | per-key |  |  |  |
| `workers.integrations[].retry.statuses` | required | refused | replace | 1..32 distinct 400..599 |  |  |
| `workers.integrations[].retry.honor_retry_after` | default `false` | refused | leaf |  |  |  |
| `workers.integrations[].oauth2` | off | same-as-omitted | per-key |  |  | `token_url!` `client_id_env!` `client_secret_env!` `scope?` `auth_method` |
| `workers.integrations[].status_lookup` | off | same-as-omitted | per-key |  |  | `endpoint!` `key_param!` `applied_statuses` `applied_json_pointer?` `applied_values` `not_applied_statuses` |
| `workers.integrations[].stream` | off | same-as-omitted | per-key |  |  | `format!` `max_frame_bytes!` `max_frames!` `timeout_ms!` |
| `workers.outbound_webhooks` | empty | refused | replace |  |  |  |
| `workers.outbound_webhooks[]` | n/a | refused | per-key |  |  | `name!` `signing_secret_env!` `previous_signing_secret_envs` `timeout_ms` `max_request_bytes` |
| `workers.outbound_webhooks[].allow_loopback` | default `false` | refused | leaf |  | 안전 기본값 해제(explicit-true): loopback 주소로의 outbound 연결 제한이 풀림 |  |
| `workers.models` | empty | refused | replace |  |  |  |
| `workers.models[]` | n/a | refused | per-key |  |  | `name!` `integration!` `provider_model!` `max_input_bytes!` `max_output_tokens!` `allow_system_messages` |
| `workers.models[].budget` | off | same-as-omitted | per-key |  |  | `tokens!` `window_seconds!` |
| `workers.runtime_executable` | unset | same-as-omitted | leaf |  |  |  |
| `workers.read_only_paths` | empty | refused | replace |  |  |  |
| `workers.environment` | empty | refused | replace | at most 32 entries, valid names, values up to 8192 bytes |  |  |
| `workers.isolation` | default `"auto"` | refused | leaf | auto, mac_net_deny, mac_sandbox or linux_bubblewrap | 하한: no value turns worker isolation off |  |
| `workers.cgroup_root` | unset | same-as-omitted | leaf | absolute path; requires workers.resource_limits |  |  |
| `workers.resource_limits` | off | same-as-omitted | per-key |  |  | `memory_bytes!` `pids_max!` `cpu_quota_micros!` `cpu_period_micros!` |
| `workers.mongo` | off | same-as-omitted | per-key |  |  | `uri_env!` `database!` `max_pool_size` `timeout_ms` `write_collections` `ensure_indexes` |
| `workers.redis` | off | same-as-omitted | per-key |  |  | `uri_env!` `prefixes!` `timeout_ms` `max_in_flight` `tls_ca_file?` |
| `static_mounts[]` | n/a | refused | per-key |  |  | `prefix!` `directory!` `timeout_ms` `max_lifetime_ms` `access` |
| `file_mounts[]` | n/a | refused | per-key |  |  | `prefix!` `bucket!` |
| `rest_routes[]` | n/a | refused | per-key |  |  |  |
| `rest_routes[]<read>` | n/a | refused | per-key |  |  | `path!` `operation!` |
| `rest_routes[]<apply>` | n/a | refused | per-key |  |  | `path!` `transition!` |
| `rest_routes[]<create>` | n/a | refused | per-key |  |  | `path!` `resource!` |
| `objects<local>` | n/a | refused | per-key |  |  | `directory!` |
| `objects<local>.max_bytes` | default `5368709120` | refused | leaf | at least 1 |  |  |
| `objects<local>.max_total_bytes` | default `10737418240` | refused | leaf | at least 1; per owner |  |  |
| `objects<local>.max_objects` | default `1000` | refused | leaf | at least 1; per owner |  |  |
| `objects<s3>` | n/a | refused | per-key |  |  | `endpoint!` `bucket!` `region!` `access_key_env!` `secret_key_env!` `session_token_env?` `ca_file?` |
| `objects<s3>.max_total_bytes` | default `10737418240` | refused | leaf | 1..=i64::MAX; per owner |  |  |
| `objects<s3>.max_objects` | default `1000` | refused | leaf | 1..=100000 |  |  |
| `objects<s3>.scan_interval_secs` | unset | same-as-omitted | leaf | 60..=604800 |  |  |
| `objects<s3>.scan_page_keys` | default `250` | refused | leaf | 1..=1000 |  |  |
| `objects<s3>.scan_max_pages_per_tick` | default `4` | refused | leaf | 1..=100 |  |  |
| `objects<s3>.scan_lease_secs` | default `300` | refused | leaf | 1..=86400 |  |  |
| `objects<gcs_hmac>` | n/a | refused | per-key |  |  | `bucket!` `access_key_env!` `secret_key_env!` |
| `objects<gcs_hmac>.max_total_bytes` | default `10737418240` | refused | leaf | 1..=i64::MAX; per owner |  |  |
| `objects<gcs_hmac>.max_objects` | default `1000` | refused | leaf | 1..=100000 |  |  |
| `objects<gcs_hmac>.scan_interval_secs` | unset | same-as-omitted | leaf | 60..=604800 |  |  |
| `objects<gcs_hmac>.scan_page_keys` | default `250` | refused | leaf | 1..=1000 |  |  |
| `objects<gcs_hmac>.scan_max_pages_per_tick` | default `4` | refused | leaf | 1..=100 |  |  |
| `objects<gcs_hmac>.scan_lease_secs` | default `300` | refused | leaf | 1..=86400 |  |  |
| `broker.providers` | empty | refused | replace |  |  |  |
| `broker.providers[]` | n/a | refused | per-key |  |  |  |
| `broker.providers[]<kafka>` | n/a | refused | per-key |  |  | `name!` `bootstrap_servers!` `timeout_ms` |
| `broker.providers[]<kafka>.security` | required | refused | variant |  |  |  |
| `broker.providers[]<kafka>.security<tls>` | n/a | refused | per-key |  |  | `ca_location?` |
| `broker.providers[]<kafka>.security<sasl_tls>` | n/a | refused | per-key |  |  | `mechanism!` `username!` `password_env!` `ca_location?` |
| `broker.providers[]<kafka>.security<plaintext>` | n/a | refused | per-key |  |  |  |
| `broker.providers[]<kafka>.security<plaintext>.allow_insecure_transport` | default `false` | refused | leaf |  | 안전 기본값 해제(explicit-true): 암호화되지 않은 전송이 허용됨 |  |
| `broker.providers[]<kafka>.allow_private_networks` | default `false` | refused | leaf |  | 안전 기본값 해제(explicit-true): 사설망 주소로의 outbound 연결 제한이 풀림 |  |
| `broker.providers[]<rabbit_mq>` | n/a | refused | per-key |  |  | `name!` `uri_env!` `timeout_ms` |
| `broker.providers[]<rabbit_mq>.allow_private_networks` | default `false` | refused | leaf |  | 안전 기본값 해제(explicit-true): 사설망 주소로의 outbound 연결 제한이 풀림 |  |
| `broker.providers[]<rabbit_mq>.allow_insecure_transport` | default `false` | refused | leaf |  | 안전 기본값 해제(explicit-true): 암호화되지 않은 전송이 허용됨 |  |
| `broker.outbound` | empty | refused | replace |  |  |  |
| `broker.outbound[]` | n/a | refused | per-key |  |  | `owner!` `queue!` |
| `broker.outbound[].destination` | required | refused | variant |  |  |  |
| `broker.outbound[].destination<kafka>` | n/a | refused | per-key |  |  | `provider!` `topic!` |
| `broker.outbound[].destination<rabbit_mq>` | n/a | refused | per-key |  |  | `provider!` `exchange!` `routing_key!` |
| `broker.inbound` | empty | refused | replace |  |  |  |
| `broker.inbound[]` | n/a | refused | per-key |  |  | `provider!` `owner!` `queue!` `max_deliveries` `ttl_ms` |
| `broker.inbound[].source` | required | refused | variant |  |  |  |
| `broker.inbound[].source<kafka>` | n/a | refused | per-key |  |  | `topic!` `group_id!` `dead_letter_topic!` |
| `broker.inbound[].source<rabbit_mq>` | n/a | refused | per-key |  |  | `queue_name!` `dead_letter_exchange!` `dead_letter_routing_key!` |
| `broker.lease_ms` | default `15000` | refused | leaf |  |  |  |
| `broker.poll_ms` | default `250` | refused | leaf |  |  |  |
| `secrets.provider` | required | refused | per-key |  |  | `kind!` `addr!` `mount` `namespace?` `timeout_ms` `ca_file?` `token_env?` `token_file?` |
| `secrets.map` | required | refused | replace |  |  |  |
| `secrets.refresh` | off | same-as-omitted | per-key |  |  | `interval_seconds!` `max_stale_seconds!` |
| `rate_policies[]` | n/a | refused | per-key |  |  | `name!` `scope!` `routes!` `actions` `unit` `limit!` `window_ms!` |
| `rag.client_index` | default `false` | refused | leaf | requires max_owner_chunks on every corpus |  |  |
| `rag.corpora` | required | refused | replace |  |  |  |
| `rag.corpora[]` | n/a | refused | per-key |  |  | `name!` `embedding_provider!` `answer_provider?` `dimensions!` `chunk_chars!` `overlap_chars` `max_document_bytes!` `max_document_chunks!` `max_corpus_chunks!` `max_owner_chunks?` `max_top_k!` `max_context_chars!` `max_prompt_tokens!` `max_answer_tokens!` `timeout_ms!` |
| `rag.embedding_providers` | empty | refused | replace |  |  |  |
| `rag.embedding_providers[]` | n/a | refused | per-key |  |  | `name!` `endpoint!` `model!` `api_key_env!` `timeout_ms` `max_batch_items` `max_in_flight` |
| `rag.answer_providers` | empty | refused | replace |  |  |  |
| `rag.answer_providers[]` | n/a | refused | per-key |  |  | `name!` `endpoint!` `model!` `api_key_env!` `timeout_ms` `max_in_flight` |
| `encryption<env>` | n/a | refused | per-key |  |  | `name!` `active!` |
| `encryption<file>` | n/a | refused | per-key |  |  | `path!` `active!` |
| `encryption<spec>` | n/a | refused | per-key |  |  | `spec!` `active!` |
| `schedules[]` | n/a | refused | per-key |  |  | `name!` `operation!` `cron!` `timezone` `input?` `principal!` `tenant?` `misfire_grace_ms` `catch_up_limit` |
| `webhooks[]` | n/a | refused | per-key |  |  | `name!` `path!` `operation!` `principal!` `tenant?` `secret_env!` `previous_secret_envs` `max_body_bytes` |
| `webhooks[].signature` | required | refused | variant |  |  |  |
| `webhooks[].signature<hmac-sha256>` | n/a | refused | per-key |  |  | `header!` `prefix` `base64` |
| `webhooks[].signature<stripe>` | n/a | refused | per-key |  |  | `tolerance_seconds` |
| `webhooks[].signature<standard-webhooks>` | n/a | refused | per-key |  |  | `tolerance_seconds` |
| `outbox_handlers[]` | n/a | refused | per-key |  |  | `topic!` `operation!` `principal!` `tenant?` |
| `message_handlers[]` | n/a | refused | per-key |  |  | `queue!` `operation!` `principal!` `tenant?` `owner?` |
| `job_policies[]` | n/a | refused | per-key |  |  | `operation` `operations` `max_attempts` `retry_uncaught_errors` `backoff` |
| `job_policies[].backoff` | default `every key at its default` | refused | per-key |  |  | `initial_ms` `max_ms` `multiplier` `jitter` |
| `job_policies[].backoff.initial_ms` | default `1000` | refused | leaf | 100..=60000 |  |  |
| `job_policies[].backoff.max_ms` | default `30000` | refused | leaf | 100..=3600000 |  |  |
| `job_policies[].backoff.multiplier` | default `2` | refused | leaf | 1..=4 |  |  |
| `job_policies[].backoff.jitter` | default `none` | refused | leaf | none or full |  |  |
| `file_policies[]` | n/a | refused | per-key |  |  | `bucket!` `max_bytes?` |
| `file_policies[].types` | required | refused | replace |  |  |  |
| `file_policies[].types[]` | n/a | refused | per-key |  |  | `media_type!` `extensions!` |
| `file_policies[].archive` | default `every key at its default` | refused | per-key |  |  | `max_entries` `max_expanded_bytes` `max_ratio` `allow_nested` |
| `file_scan.scanner` | required | refused | variant |  |  |  |
| `file_scan.scanner<clamd>` | n/a | refused | per-key |  |  | `address!` `timeout_ms` |
| `file_scan.scanner<clamd>.allow_loopback` | default `false` | refused | leaf |  | 안전 기본값 해제(explicit-true): loopback 주소로의 outbound 연결 제한이 풀림 |  |
| `file_scan.scanner<clamd>.allow_private_networks` | default `false` | refused | leaf |  | 안전 기본값 해제(explicit-true): 사설망 주소로의 outbound 연결 제한이 풀림 |  |
| `user_oauth.previous_keys` | empty | refused | replace |  |  |  |
| `user_oauth.previous_keys[]` | n/a | refused | per-key |  |  | `encryption_key_env!` `key_id!` `key_version!` |
| `user_oauth.providers` | required | refused | replace |  |  |  |
| `user_oauth.providers[]` | n/a | refused | per-key |  |  | `name!` `authorize_url!` `token_url!` `revoke_url?` `client_id_env!` `client_secret_env!` `scopes` `redirect_uri!` `auth_method` `timeout_ms` `flow_ttl_seconds` `dns_refresh_seconds` |
| `user_oauth.providers[].allow_loopback` | default `false` | refused | leaf |  | 안전 기본값 해제(explicit-true): loopback 주소로의 outbound 연결 제한이 풀림 |  |
| `user_oauth.providers[].allow_private_networks` | default `false` | refused | leaf |  | 안전 기본값 해제(explicit-true): 사설망 주소로의 outbound 연결 제한이 풀림 |  |
| `user_oauth.providers[].id_token` | off | same-as-omitted | per-key |  |  | `issuer!` `jwks_url!` `algorithms` `leeway_seconds` `max_age_seconds` |
| `privacy.verification` | off | same-as-omitted | per-key |  |  | `purposes!` `min_response_ms` |
| `privacy.verification.delivery` | off | same-as-omitted | per-key |  |  | `url!` `secret_env!` `timeout_ms` `max_attempts` |
| `privacy.consent` | off | same-as-omitted | per-key |  |  | `purposes!` |
| `privacy.export` | off | same-as-omitted | per-key |  |  | `ttl_secs` |
| `privacy.export.reads` | empty | refused | replace |  |  |  |
| `privacy.export.reads[]` | n/a | refused | per-key |  |  | `name!` `query!?` |
| `privacy.erase` | off | same-as-omitted | per-key |  |  |  |
| `privacy.erase.resources` | empty | refused | replace |  |  |  |
| `privacy.erase.resources[]` | n/a | refused | per-key |  |  | `resource!` `owner_field!` `disposition!` `anonymize` |
| `tenancy.membership` | required | refused | per-key |  |  | `resource!` `actor!` `tenant!` `active!` |
| `otlp.headers` | empty | refused | replace | no credential-looking header names |  |  |
| `otlp.header_envs` | empty | refused | replace |  |  |  |
| `rollout.refresh_secs` | default `5` | refused | leaf | 1..=300 |  |  |
| `rollout.max_staleness_secs` | default `30` | refused | leaf | at least twice refresh_secs, at most 3600 |  |  |
<!-- END GENERATED: config-interpretation-table -->
