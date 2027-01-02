# 서버 인프라와 확장 경계

이 문서는 현재 구현된 설정과 API를 설명한다. 작은 관리 파일은 기존 PostgreSQL `bytea` 저장을 유지한다. 대용량 객체는 선택한 별도 저장소를 사용한다. 디렉터리 URL hosting은 서버 디렉터리를 노출하는 기능이며 DB 파일 저장을 바꾸지 않는다.

## 기본값과 서버 설정

기존 서비스 설정에 필요한 항목만 추가한다. 아래는 **실제 설정 필드**를 보여주는 부분 예제이며 `auth`, `schema` 등 기존 필수 설정은 생략했다. 공개 노출은 `access:"public"`을 명시해야 한다. 상대 경로는 서비스 프로세스 작업 디렉터리 기준이다.

```json
{
  "file_mounts": [{"prefix":"/reports","bucket":"reports"}],
  "static_mounts": [
    {"prefix":"/assets", "directory":"./public", "access":"public", "timeout_ms":5000, "max_lifetime_ms":900000},
    {"prefix":"/downloads", "directory":"./downloads", "access":"authenticated"}
  ],
  "objects": {
    "kind":"local", "directory":"./objects", "max_bytes":1073741824,
    "max_total_bytes":10737418240, "max_objects":1000
  },
  "object_transfer_lifetime_ms":900000,
  "retention":{"outbox_dispatched_days":30, "outbox_unhandled_days":null, "events_days":null},
  "db_pool":{"max_size":16,"acquire_timeout_ms":2000,"idle_timeout_ms":60000},
  "rate_limit":{"limit":120,"window_ms":60000},
  "limits":{"connections":64,"workers":4,"jobs":2,"job_calls":64,"write_calls":20,"uploads":4,"per_principal_realtime":4,"per_principal_workers":2,"per_principal_uploads":2},
  "realtime":{"enabled":true,"max_connections":32,"max_lifetime_ms":900000,"heartbeat_ms":15000,"poll_ms":250,"query_poll_ms":5000},
  "messaging":{"enabled":true,"client_publish":false,"client_consume":false},
  "workers":{
    "directory":"./extensions", "language":"python", "isolation":"auto",
    "runtime_executable":"/opt/aip/venv/bin/python",
    "environment":{"PYTHONPATH":"/opt/aip/python-packages"},
    "read_only_paths":["/opt/aip/python-packages"]
  }
}
```

알 수 없는 설정 필드는 거부하며, `limits`는 프로세스별 제한이다. 여러 인스턴스의 합계 제한은 배포 환경에서 별도로 관리한다. `connections` 기본 64, 동기 worker 4, durable job 2, object transfer/control 4다. `job_calls`(기본 64, 1~2000)는 durable job 한 attempt의 ctx 호출 수, `write_calls`(기본 20, 1~200)는 쓰기 확장 한 호출의 ctx 호출 수다. 기본값을 한곳에 모은 표는 [기본 한도](OPERATIONS.md#기본-한도)에 있다. 실시간 연결도 전체 HTTP 연결 수에 포함된다. 실시간 연결 상한은 일반 요청을 위한 연결 한 개를 남기도록 전체 연결 수보다 작게 제한한다. 설정값 0이나 허용 상한을 넘긴 값은 시작 시 거부한다. `jobs_retained`(기본 10,000, 1~10,000,000)는 한 principal이 결과를 아직 가진 job(실행 중이거나 24시간 결과 보존 안에 끝난 job)을 동시에 몇 개까지 둘 수 있는지를 정한다. 결과가 만료된 job의 30일 멱등 기록은 세지 않는다. 설정된 service 주체(trigger)는 이 상한이 없다. 하루 N개를 지속하는 principal은 N 이상으로 올린다([작업 보존과 처리량](MANAGED-EXECUTION.md#작업-보존과-처리량)).

`per_principal_realtime`(기본 4)·`per_principal_workers`(기본 2)·`per_principal_uploads`(기본 2)는 한 principal이 동시에 쥘 수 있는 실시간 연결·동기 worker(RAG 포함)·object 전송 수다. 전역 상한과 함께 적용되므로 인증된 한 사용자가 전역 슬롯을 모두 차지해 다른 사용자를 막을 수 없다. 0은 시작 시 거부한다. 초과하면 `WIRE.SERVER_BUSY`/`WIRE.WORKER_BUSY`/`WIRE.OBJECT_CAPACITY`다. durable job 실행 슬롯(`jobs`)은 principal별로 나누지 않으며 principal당 활성 job 100개 상한만 있다.

`connections:1`은 실시간 연결을 허용하지 않는다. HTTP·durable DB 연결은 `db_pool`의 프로세스별 pool을 공유한다. 정상 반환 때 `ROLLBACK`과 `DISCARD ALL`로 세션 상태를 초기화하며, 취소·오류·reset 실패 연결은 재사용하지 않는다. 대기 시간이 지나면 요청을 거부한다. idle 만료는 다음 checkout 때 정리한다. 인증 제공자·마이그레이션·별도 RAG pool·broker relay(설정 provider당 1개, 최대 32개)의 연결도 PostgreSQL 전체 연결 예산에 포함해야 한다.

선택적 `rate_limit`은 같은 PostgreSQL schema를 쓰는 인스턴스 사이에서 계정과 고정 경로 분류별 quota를 공유한다. DB 시계와 원자적 갱신을 쓰는 슬라이딩 창(11개 부분 창, 경계의 2배 통과 없음) 방식이며 PostgreSQL과 MySQL(meta schema의 `aip_rate_limits`, `adopt-external --apply`로 생성)을 지원하고, 세션 재발급으로 계정 quota를 초기화하지 않는다. 초과하면 HTTP 429와 `Retry-After`, DB 오류면 실행 거부다. 브라우저 WebSocket은 첫 인증 프레임 뒤 검사하므로 초과 오류는 WebSocket error frame이다. 정적 공개 mount의 익명 quota는 공유 bucket이다. IP별 DDoS 방어는 아니며, TLS proxy의 요청 크기·연결 제한도 필요하다. `rate_limit`를 생략하거나 빈 객체 `{}`를 쓰면 principal·경로 분류별 분당 600회의 기본값이 켜진다. 객체의 `limit` 또는 `window_ms` 중 하나만 재정의해도 나머지는 기본값을 유지한다(예: `"rate_limit":{"limit":1200}`). 명시적으로 `"rate_limit":null`을 쓰면 기존과 같이 끈다. 필드 단위 `null`, 알 수 없는 키, 잘못된 범위는 거부한다. 시작할 때 인프라 schema에 limiter 테이블을 만든다.

선택적 `job_pools`(예: `"job_pools":{"payments":4,"default":2}`)는 이 인스턴스가 서빙할 job queue와 queue별 동시 실행 상한이다. 없으면 모든 queue를 `limits.jobs`개까지 실행한다. 있으면 나열한 queue만, 각자의 상한으로 실행하고 `limits.jobs`는 쓰지 않는다. 상한은 1~32, 합은 32 이하이며 정의가 선언하지 않은 queue 이름(`default` 제외)이나 형식이 틀린 이름은 시작을 거부한다. 설명은 [queue와 worker pool](MANAGED-EXECUTION.md#queue와-worker-pool)에 있다.

외부 HTTP integration의 outbound 호출 한도(`workers.integrations[].rate_limit`, `principal_rate_limit`)는 같은 `aip_rate_limits` 표(MySQL은 `aip_egress_limits`)를 쓰는 별도 scope이며 inbound `rate_limit`과 독립이다. inbound를 `null`로 꺼도 outbound 한도를 선언하면 시작 때 표를 만든다. 설정과 의미는 [Outbound rate limit](MANAGED-EXECUTION.md#outbound-rate-limit)에 있다.

rate limiting과 RAG는 앱 schema 이름의 digest로 파생한 별도 `aip_infra_<digest>` schema에 저장한다. 앱 migration의 구조 지문을 유지하기 위한 분리다. 시작 시 schema/table 생성 권한이 필요하며 권한이 없으면 시작을 거부한다. 앱 schema만 선택하는 백업에는 이 데이터가 포함되지 않는다. 인프라 schema도 함께 백업하고, 앱 삭제·owner 폐기 시 데이터 보존과 정리를 별도로 수행한다. 앱 schema 삭제만으로 자동 삭제하지 않는다.

### 기록 보존 정리(`retention`)

서버가 쌓는 기록 중 다른 정리 경로가 없는 것을 정해진 기간 뒤에 지운다. 값은 1~3650일의 정수이고, 범위를 벗어나면 시작 시 거부한다. 정리는 durable job collector가 60초마다 한 인스턴스(advisory lock)에서만 돌린다.

| 설정 | 기본 | 지우는 대상 |
| --- | --- | --- |
| `outbox_dispatched_days` | 30 | relay가 job으로 넘긴 outbox 행과 dispatch 기록을, 넘긴 뒤 이 기간이 지나면 지운다. `outbox_handlers`가 있을 때만 일어난다 |
| `outbox_unhandled_days` | `null`(보존) | handler가 없는 topic의 outbox 행을, 쓴 뒤 이 기간이 지나면 지운다. 운영자가 DB에서 직접 읽는 행일 수 있어 기본은 지우지 않는다. handler가 있는 topic의 미전달 행은 job이 받아야 할 행이므로 이 설정과 무관하게 지우지 않는다 |
| `events_days` | `null`(보존) | 발행 뒤 이 기간이 지난 이벤트. stream마다 최근 1,000개만 남기는 개수 상한은 이 설정과 별개로 항상 적용된다. 지운 범위의 cursor는 빈 구간이 아니라 `WIRE.CURSOR_EXPIRED`를 받는다. 멱등 key 장부와 stream head는 유지한다 |

한계: outbox 행 정리는 id 순서로 가장 오래된 행부터 한 번에 1,000개씩 최대 10번 지우고 첫 번째로 젊은 행에서 멈춘다. `aip_events`의 `created_at`에는 index가 없어(앱 migration 지문을 바꾸지 않으려는 선택) 이벤트 정리는 10분마다 events 테이블을 한 번 훑고 한 번에 최대 1,000개 stream을 처리한다. 이벤트가 수백만 건인 서비스는 이 비용을 감안해 `events_days`를 켠다. 근거 테스트는 `engine/aip-transport/src/durable.rs`의 `retention_tests`와 `crates/aip-execution/tests/events.rs`다.

## 디렉터리 hosting

`static_mounts`는 별도 controller 없이 URL prefix와 서버 경로를 연결한다. GET/HEAD, MIME, ETag/If-None-Match, 단일 byte Range를 지원한다. 디렉터리 목록, symlink, 경로 순회, 특수 파일은 허용하지 않는다. 파일은 descriptor 기준으로 열고 작은 버퍼로 전송한다. idle write timeout과 전체 전송 수명을 함께 제한한다.

`authenticated`는 유효한 세션을 가진 사용자 모두에게 해당 mount를 허용한다. 사용자별 파일 ACL이나 조직별 ACL이 필요한 파일에는 이를 대신 사용하면 안 된다. 인증된 응답은 `Cache-Control: private, no-store`를 사용한다. principal 폐기는 새 요청에서 확인하며, 이미 전송한 bytes를 회수하지 않는다. 진행 중 정적 스트림의 매 chunk 권한 재검증은 제공하지 않는다.

`file_mounts`는 PostgreSQL 관리 파일을 설정한 URL로 제공한다. 예를 들어 `{"prefix":"/reports","bucket":"reports"}`이면 `GET/HEAD /reports/{fileId}`에서 바이너리를 내려받는다. 저장은 기존 bytea 그대로이고, 안정적인 principal owner, 현재 인증·폐기 기준, 배포 상태와 bucket capability를 검증한다. 공개 파일 링크가 아니므로 Bearer token이 필요하다. 이미 저장한 파일 ID를 경로로 사용하며 임의 SQL이나 저장 경로를 노출하지 않는다.

## 파일과 대용량 객체

| 경로 | 저장 | 목적 |
| --- | --- | --- |
| `/files/*`, `ctx.files`, 설정한 `file_mounts` | PostgreSQL bytea | 작은 관리 파일, job effect journal과 원자적 기록 |
| `/objects/*`, local | 서버 filesystem | 큰 파일을 JSON/base64 없이 streaming |
| `/objects/sign`, multipart | S3 호환 저장소 | 서버를 거치지 않는 signed transfer |
| 설정한 mount prefix | 기존 서버 디렉터리 | 배포 assets 또는 인증된 다운로드 |

### 관리 파일 내용 정책 (`file_policies`)

기본 상태에서 관리 파일은 `mediaType`이 `type/subtype` 형식인지만 본다. 선언한 형식과 실제 바이트가 같은지, 파일 이름의 확장자가 형식과 맞는지는 확인하지 않는다. 버킷마다 정책을 두면 `/files/put`과 job의 `ctx.files.put`이 같은 지점에서 내용을 검사하고, 맞지 않으면 아무것도 저장하지 않고 `WIRE.FILE_REJECTED`(재시도 불가)를 돌려준다. 정책이 없는 버킷은 이전과 똑같이 동작한다.

```json
"file_policies": [{
  "bucket": "uploads",
  "types": [
    {"media_type": "image/png", "extensions": ["png"]},
    {"media_type": "application/zip", "extensions": ["zip"]},
    {"media_type": "text/plain", "extensions": ["txt"]}
  ],
  "max_bytes": 262144,
  "archive": {"max_entries": 100, "max_expanded_bytes": 8388608, "max_ratio": 100, "allow_nested": false}
}]
```

- 허용 형식은 `image/png`, `image/jpeg`, `image/gif`, `image/webp`, `application/pdf`, `application/zip`, `text/plain`, `text/csv`, `application/json`이다. 이 목록 밖의 형식(`image/svg+xml`, `text/html` 등)은 내용을 확인할 방법이 없으므로 정책에 쓸 수 없고, 정책이 있는 버킷은 거절한다. 설정 오류(없는 버킷, 중복 버킷, 알 수 없는 key, 실행 가능한 확장자, 범위 밖 한도)는 `FILE_POLICY_CONFIG` 또는 시작 거부다. job이 선언하지 않은 버킷의 정책은 아무것도 지키지 못하므로 시작을 거부한다.
- 검사는 선언한 형식이 허용 목록에 있는지, 바이트가 그 형식인지(magic과 구조적 끝: PNG의 IEND, JPEG의 EOI, GIF의 trailer, WebP의 RIFF 길이, PDF의 `%%EOF`, JSON 파싱, 텍스트는 UTF-8과 제어 문자 없음), 이름이 허용 확장자로 끝나는지, 이름 중간에 실행 가능한 확장자(`shell.php.png`)나 bidi·제어 문자, 앞뒤 점이 없는지를 본다. 끝 뒤에 붙인 payload(이미지 뒤의 PHP, JPEG 뒤의 zip)는 거절한다.
- zip은 헤더를 믿지 않는다. 중앙 디렉터리를 읽고 항목마다 deflate를 실제로 풀어(한도 + 1바이트에서 중단) 선언한 크기·CRC와 비교한다. 거부 대상은 `..`·절대 경로·`\`·드라이브·제어 문자 이름과 중복 이름, 암호화 항목, Unix symlink 항목, 항목 수 초과, 압축률 초과, 전체 실제 팽창량 초과, 중첩 archive 확장자(`allow_nested`로 허용), zip64·다중 디스크·끝에 데이터가 붙은 archive다. 압축 해제 결과는 저장하지 않으므로 서버는 폭탄을 풀어 둔 상태로 두지 않는다.
- 다운로드 권한은 바뀌지 않는다. 파일은 계속 owner 범위에서만 읽히고, `file_mounts`는 `private, no-store`, `nosniff`, `attachment`로 내보낸다.

정책 자체는 악성코드 검사기가 아니다. 정상 구조의 PDF나 이미지에 담긴 exploit, `text/plain`에 담긴 HTML 문자열은 막지 않는다. 그 층은 아래 격리 검사가 맡는다.

#### 격리와 비동기 검사 (`file_scan`)

`file_scan`을 설정하면 지정한 버킷의 새 파일은 `PENDING`으로 저장되고, 검사기가 `ACCEPTED`로 판정하기 전에는 읽을 수 없다. `file_scan`이 없으면 어떤 동작도 바뀌지 않는다.

```json
"file_scan": {
  "buckets": ["uploads"],
  "scanner": {"kind": "clamd", "address": "clamav.internal:3310", "timeout_ms": 20000, "allow_private_networks": true},
  "poll_ms": 1000, "batch": 8, "lease_seconds": 120, "max_pending_seconds": 86400
}
```

- 상태는 `PENDING`, `ACCEPTED`, `REJECTED`다. 격리 버킷에 `/files/put`이나 job의 `ctx.files.put`으로 저장하면 응답과 job 결과의 `file.scan`이 `PENDING`이다. 격리 대상이 아닌 버킷은 `scan` 필드가 없다.
- `PENDING`인 파일을 `/files/get`, `file_mounts`, job의 `ctx.files.get`으로 읽으면 `WIRE.FILE_SCAN_PENDING`(availability, 나중에 재시도)이다. `REJECTED`는 `WIRE.FILE_REJECTED`다. 소유자는 어느 상태의 파일이든 `/files/delete`로 지울 수 있다.
- 여러 서버가 검사 작업을 나누어도 현재 claim의 시도 번호와 만료되지 않은 DB lease를 가진 검사기만 판정 또는 재시도 일정을 기록한다. 이미 만료되었거나 다른 서버가 다시 claim한 결과는 무효이며, 삭제된 파일이나 이미 완료된 파일도 다시 판정하지 않는다. lease에 남은 시간 안에서만 검사기를 기다리고 결과 기록 여유를 남긴다(기존 설정값·기본값은 그대로). 검사 응답은 종료 문자가 있는 제한된 한 줄만 판정으로 인정한다. 끊겨서 `stream: OK`만 도착했거나 응답이 불완전하면 실패로 간주해 격리를 유지하며 기존 backoff/max_pending 정책에 따른다.
- 상태는 별도 additive 표에 둔다. PostgreSQL은 `<deployment schema>.aip_file_scans`, MySQL은 meta schema의 `aip_managed_file_scans`다(파일 삭제 시 함께 지워진다). 검사 기록이 없는 파일은 읽을 수 있으므로, `file_scan`을 켜기 전에 저장한 파일과 격리하지 않는 버킷은 그대로다. PostgreSQL은 시작할 때 표를 만들 권한이 있으면 만들고, 없으면 `aip service provision`으로 만든다. MySQL은 migration 계정으로 `adopt-external --apply`를 다시 실행해야 하며, 표가 없으면 시작을 거부한다.
- 검사 worker는 서버 인스턴스마다 돈다. 기한이 된 `PENDING` 행을 lease(`FOR UPDATE SKIP LOCKED`)로 잡아 clamd `INSTREAM`으로 보낸다. 깨끗하면 `ACCEPTED`, 감염이면 `REJECTED`로 바꾸면서 같은 트랜잭션에서 바이트를 비운다. 검사기에 닿지 못하거나 응답이 이상하면 `PENDING`으로 남기고 `min(2^시도 횟수, 256)`초 뒤 다시 시도한다(fail closed). `max_pending_seconds`가 지나도록 판정을 못 받으면 사유 `timeout`으로 거절한다.
- 검사기 주소는 검사할 때마다 해석해 확인한다. IPv4-mapped IPv6 주소도 동일한 IPv4 endpoint로 판단한다. link-local과 metadata 대역은 항상 거부하고, loopback은 `allow_loopback`, 사설망은 `allow_private_networks`를 명시해야 한다. 검사기는 `clamd` 하나다. 다른 검사기를 쓰려면 `aip_execution::file_scan::Scanner`를 구현하는 adapter가 필요하다.
- 롤아웃: 이 lease fence를 적용할 때 기존 handle-only 판정/재시도 worker를 먼저 drain하거나 중지하고, 동일하게 고도화된 scanner worker만 가동한다. 스키마 변경은 없지만 구버전 binary의 UPDATE에는 fence가 없어 신/구 worker 혼합 가동의 안전성 또는 무중단 전환을 보장하지 않는다.
- 격리 버킷은 job이 선언한 `files` 버킷이어야 하고(오타는 시작 거부), 한도는 검증한다. 지표는 `aip_file_scan_total{outcome=accepted|rejected|timeout|deferred|store_error}`다.
- 실측: ClamAV `clamd` 컨테이너와 EICAR 시험 파일로 PostgreSQL(`spikes/spike-v6-transport/tests/file_scan.rs`)과 MySQL(`crates/aip-cli/tests/mysql_file_scan.rs`)을 검증한다. 시험은 `AIP_TEST_CLAMD=host:port`가 필요하다.

Local object ID는 UUID이며 클라이언트가 저장 경로를 지정하지 않는다. 검증된 issuer·subject·관리형 actor(활성 tenant가 있으면 tenant 포함)로 안정적인 owner namespace를 정한다. 폐기 기준(`min_iat`)은 현재 인증 검증에 적용하고 owner ID에는 넣지 않는다. 폐기된 토큰은 거절되지만 같은 주체·actor의 새 유효한 재바인드 후에는 기존 owner의 객체와 quota가 유지된다([S-36/O-07 보안 감사](../plan-docs/reviews/2026-10-13-security-audit.md)). 로컬 API는 다음과 같다. raw 요청에는 Bearer token과 `x-aip-contract`를 보낸다.

- `POST /objects/put`: Content-Length와 Content-Type, binary body. 응답의 `id`로 조회한다.
- `GET /objects/{id}`, `HEAD /objects/{id}`, `DELETE /objects/{id}`.

기본 단일 객체 상한은 5GiB, owner별 합계 10GiB·1,000개다. 크기와 개수는 서버에서 조정한다. namespace 단위 비차단 파일 잠금으로 여러 프로세스의 업로드 quota 경쟁을 막는다. 이 owner quota는 전체 filesystem의 남은 공간이나 서비스 전체 quota를 대체하지 않는다. 서버별 전용 volume quota도 설정해야 한다. GET/HEAD는 다운로드용 attachment, nosniff, private/no-store 헤더를 사용한다. opaque ID와 owner 경계를 검사하며 filesystem 경로 교체에는 descriptor 상대 접근과 `O_NOFOLLOW`를 사용한다.

S3 설정은 `objects`를 다음으로 교체한다. 환경 변수 이름만 설정에 둔다.

```json
{"kind":"s3","endpoint":"https://objects.example.com","bucket":"app-files","region":"us-east-1","access_key_env":"AIP_OBJECT_ACCESS_KEY","secret_key_env":"AIP_OBJECT_SECRET_KEY"}
```

선택 필드 `max_total_bytes`(기본 10GiB)와 `max_objects`(기본 1,000)는 owner별 합계 상한이며 `gcs_hmac`에도 있다. 0이나 허용 범위를 넘는 값은 시작 시 거부한다(`max_objects`는 최대 100,000). S3 객체를 쓰려면 배포 fence가 있는 `aip service serve`여야 한다.

TypeScript 제품 client의 실제 API:

```ts
const signed = await client.objects.sign({method:"PUT", size:file.size, contentType:"application/octet-stream"});
await fetch(signed.url, {method:signed.method, headers:signed.headers, body:file});
const confirmed = await client.objects.confirm({id:signed.id}); // provider HEAD의 실제 크기로 장부 대조
const upload = await client.objects.multipartStart({contentType:"application/octet-stream"});
const part = await client.objects.part({...upload, partNumber:1, size:chunk.size});
// 각 PUT 응답의 ETag를 모아서 complete({ ...upload, parts:[{number:1,etag}] }) 호출.
```

`POST /objects/confirm`은 인증된 owner의 접두어 안에서 `HEAD`한 크기를 장부에 반영한다. 요청은 `id`만 받으며 caller가 크기를 정할 수 없다. 장부 이전 객체와 두 번째 확인 뒤 도착한 PUT도 명시적으로 복구할 수 있고, 기존 객체가 이미 quota를 초과해도 실제 사용량을 기록해 다음 서명을 막는다. 진행 중인 PUT/DELETE의 예약·타이머는 유지하고, 활성 multipart는 완료 처리하지 않는다. 확인 실패·404는 기존 장부를 지우거나 0바이트로 바꾸지 않는다. 이 API는 소유자가 자발적으로 호출하는 복구 수단이며 자동 목록 스캔/이벤트 대조를 대신하지 않는다. 아래 미계상 한계는 확인 API를 호출하지 않은 객체에 계속 적용된다.

SigV4는 Content-Length를 서명해 선언한 크기보다 큰 PUT/part를 막는다. URL 수명은 300초다. presigned URL은 소지자가 사용할 수 있고 발급 이후 principal 폐기가 즉시 URL을 취소하지 않는다. S3 control에는 동시 실행 제한과 owner별 quota가 있다. 객체 bytes는 서버를 지나지 않으므로 서버가 **서명한 크기**를 장부(`aip_infra_<digest>.aip_object_ledger`)에 예약하고 owner 합계(기본 10GiB·1,000개, `objects`의 `max_total_bytes`·`max_objects`로 조정)에 넣어 검사한다. 넘으면 URL을 돌려주지 않고 `WIRE.QUOTA_EXCEEDED`를 낸다. 같은 객체를 다시 서명하면 이전 예약을 대체한다. 재서명은 이전 URL을 취소하지 않는다. 같은 객체나 part에 더 작은 크기를 다시 서명한 뒤 이전의 큰 URL이 사용되면 현재 예약보다 실제 저장 크기가 커질 수 있으므로, 확인·대사 전에는 하드 상한으로 간주하지 않는다. multipart는 `start`가 객체 한 개, 서명한 part 크기가 같은 part 번호는 대체되어 누적된다. `start`는 owner별 장부 잠금 아래 객체 수·사용량을 검사한 뒤 원격 초기화를 호출하고, 성공 응답의 upload id를 기록한 다음 반환한다. 원격 호출 동안 같은 owner의 장부 작업이 대기할 수 있다. 원격 응답 유실 또는 DB 기록 실패와 보상 취소 실패가 겹치면 미완료 업로드가 남을 수 있어 bucket의 미완료 multipart 수명 주기 정리가 필요하다. 아직 장부에 없는 upload id의 part 서명과 complete는 `WIRE.NOT_FOUND`다.

**quota 검증 근거 (2026-12-13).** [고정 후보 `99ca4d4`의 object-storage 실행](https://github.com/winterholic/Application-Intent-Protocol/actions/runs/49011816380/job/150752666467)에서 PostgreSQL 장부 시험 36개와 실제 TLS MinIO 목록·multipart·만료 시험이 통과했다. 10MiB에 3MiB 예약 8개가 경쟁하면 3개만 승인되며, 첫 부재 확인 뒤 늦게 끝난 업로드는 실제 크기로 확정한다. 직접 업로드한 객체는 선택적 스캔의 페이지·owner·버전 경계를 통해 대사된다. 스캔이 꺼진 상태에서 장부 이전 객체나 hold 종료 후 도착한 PUT은 자동으로 합산되지 않는다는 부정 시험도 통과했다. 이는 제한된 예약·대사 계약의 검증이며 AWS/GCS 운영 계정이나 하드 quota 보장이 아니다.

**버킷 스캔(선택, 기본 꺼짐).** 장부 도입 전에 올라간 객체나 hold가 끝난 뒤 늦게 도착한 객체는 `/objects/confirm` 없이는 합계에 들어가지 않는다. `objects`(`s3`, `gcs_hmac`)에 `scan_interval_secs`(60~604800)를 주면 reconcile tick마다 owner 접두어를 `ListObjectsV2`로 조회해 장부에 반영한다. 이 요청은 제공자가 과금하므로 tick당 상한을 둔다. `scan_page_keys`(기본 250, 1~1000), `scan_max_pages_per_tick`(기본 4, 1~100, 모든 owner 합계), `scan_lease_secs`(기본 300)이며 owner별 `continuation_token`을 `aip_object_owners`에 저장해 다음 tick에서 이어 받는다. 한 owner의 전체 조회는 `scan_interval_secs`마다 한 번 시작한다. 조회 대상은 `aip_object_owners`에 등록된 owner뿐이다. 스캔을 처음 실행할 때 활성 `aip_principals`의 owner를 `aip_object_owners`에 원자적으로 한 번 시드하고 완료 표식을 남긴다. seed 이전 장부 행도 설치 때 등록하며, 이후 새 principal은 검증된 object 요청에서 등록한다. revoke된 principal의 매핑은 기존 소유권과 bucket prefix를 보존하도록 남지만, 인증은 계속 revoke를 거부한다. 키가 `<접두어>/<UUID>`가 아닌 객체는 세기만 하고 장부에 넣거나 지우지 않는다. 진행 중인 multipart 객체는 건너뛰고, 조회 시작 뒤에 바뀌었거나 삭제된 행은 오래된 목록으로 되살리거나 덮어쓰지 않으며, 이미 같은 크기인 행은 `version`을 올리지 않는다. 비용 상한은 인스턴스당 tick당 `scan_max_pages_per_tick`회 요청이고 인스턴스 수만큼 곱해진다. 제공자 쪽 비용 hard cap은 여전히 운영자가 정한다.

예약은 사용되지 않아도 시간이 지나면 정리된다. 서명한 PUT은 발급 65분 뒤(URL 수명 5분과 진행 중 업로드를 위한 1시간), part 서명이 24시간 없던 multipart는 그 시점에, 서버가 `HEAD`로 저장소를 확인한다. 객체가 있으면 실제 크기로 확정하고(계속 quota에 포함), multipart는 저장소에서 abort한 뒤 예약을 푼다. **서명한 PUT의 객체가 아직 없으면 예약을 풀지 않는다.** 서명 URL은 전송을 시작할 때만 유효하면 되므로 한 번의 `HEAD` 부재가 진행 중인 전송이 없다는 증거가 아니다. 그래서 바이트를 계속 센 채 24시간 뒤 한 번 더 확인하고, 그때도 없을 때만 푼다. 늦게 끝난 업로드가 두 번째 확인 전에 도착하면 실제 크기로 확정한다. 이 하루 동안 쓰지 않은 서명 예약도 그 바이트를 계속 차지한다(같은 객체 id를 다시 서명하면 새 예약으로 대체된다). 서명한 DELETE는 URL을 쓰지 않았을 수 있으므로 저장소가 객체 없음을 확인할 때까지 quota를 유지한다. 60초마다 모든 인스턴스가 돌지만 행마다 임대를 잡아 한 곳만 처리한다. 한계: ① 장부가 생기기 전에 올린 객체와 서버를 거치지 않고 provider에 직접 쓴 객체는 quota에 세지 않는다. ② 두 번의 확인(서명 후 약 25시간)이 끝난 뒤에도 끝나지 않은 PUT은 이후 완료되어도 세지 않는다. 따라서 이 quota는 하드 상한이 아니며 아주 느린 전송으로 우회될 수 있다. bucket 수명 주기 규칙과 provider 쪽 용량·비용 제한으로 보완하고 [릴리스 게이트](RELEASE-GATE.md#s3-owner-quota의-10-보장-범위)의 영향 분석을 따른다. ③ 이 장부는 서명한 크기 기준이며 provider 비용이나 bucket 전체 용량을 대신하지 않는다. 배포 시 bucket 정책·수명 주기·비용 제한은 여전히 설정해야 한다. provider에서 Content-Length 서명, path-style URL, ETag, CORS 동작을 검증해야 한다. [TLS MinIO 통합 workflow](../.github/workflows/object-storage.yml)는 실제 S3 호환 HTTP와 multipart를 검사한다. 이는 AWS 계정에서의 IAM·CORS·운영 연동 확인을 대체하지 않는다.

Google Cloud Storage XML API의 HMAC 호환 backend도 같은 객체 API를 사용한다. 실제 설정은 `{"kind":"gcs_hmac","bucket":"app-files","access_key_env":"AIP_GCS_HMAC_ACCESS_ID","secret_key_env":"AIP_GCS_HMAC_SECRET"}`다. endpoint는 Google Storage로 고정하고 서명 scope는 `auto/s3/aws4_request`를 사용한다. ADC·Workload Identity를 사용하는 공식 Node/Python SDK 어댑터는 [providers](providers/README.md)를 참고한다. 이 어댑터는 신뢰한 서버 bridge용이며 `gcs_hmac` 인증과 구분한다. 실제 AWS/GCP 계정 검증은 자격증명 없이 실행할 수 없다.

**제공자 점검(`aip service objects probe`).** presigned 전송은 서버를 지나지 않으므로 버킷의 CORS, IAM, 만료, multipart 설정 오류는 실제 고객 업로드에서야 드러난다. `aip service objects probe --config service.json [--origin https://app.example] [--denied-origin https://evil.example] [--unprivileged-access-key-env A --unprivileged-secret-key-env S] [--no-expiry-check]`는 설정된 `s3` 또는 `gcs_hmac` 버킷에 임시 owner 접두어를 만들어 다음을 한 번씩 수행하고 단계별 `pass`/`fail`/`skip` JSON을 출력한다. 하나라도 실패하면 종료 코드가 0이 아니다. 보고서에는 URL, 자격 증명, 응답 본문이 들어가지 않는다.

- `put-get-head`: presigned PUT/GET/HEAD가 같은 바이트를 주고받고 GET이 `attachment`를 강제하며 서명된 HEAD가 같은 크기를 말한다.
- `signature-and-size-binding`: 변조한 query와 서명한 길이보다 긴 본문을 제공자가 거부한다.
- `presigned-expiry`: 1초짜리 URL이 만료 뒤 거부된다(검사는 요청 시점에 제공자가 한다).
- `owner-prefix-isolation`, `list-scan`: 다른 owner 접두어가 객체를 보지 못하고 `ListObjectsV2` 범위가 owner 접두어다.
- `multipart-roundtrip`: 두 part, 완료, 크기 확인. `multipart-interruption`: part 하나를 올린 뒤 포기한 upload가 `ListMultipartUploads`에 보이고, abort 뒤 사라지며, abort된 upload는 완료할 수 없고, 객체가 남지 않는다.
- `iam-unprivileged-credentials`(선택): 버킷 권한이 없는 자격 증명의 presigned PUT과 서명된 DELETE, 목록 조회가 `AccessDenied`로 거부된다.
- `cors`(선택): 허용 origin은 part PUT preflight를 통과하고 응답에서 `ETag`를 읽을 수 있으며(브라우저 multipart 완료에 필요), 거부 origin은 CORS 허가를 받지 않는다.
- `cleanup`: 만든 객체와 미완료 upload를 지우고 아무것도 남지 않았음을 목록으로 확인한다. 앞 단계가 실패해도 항상 실행한다.

서버 쪽 호출이 401/403을 받으면 `objects::Error::AccessDenied`로 구분한다(만료·폐기된 자격 증명, 권한 없는 작업). 일시 장애(`Http`)와 달리 맹목적으로 재시도할 대상이 아니다. 클라이언트에는 기존 `WIRE.STORAGE_UNAVAILABLE`로만 보인다. `objects.ca_file`(S3 전용, 선택)은 사설 CA로 서명한 S3 호환 endpoint의 PEM trust anchor를 추가한다. 인증서와 host 검증은 그대로 켜져 있다.

근거 시험: MinIO(TLS)에 대한 `crates/aip-execution/tests/provider_probe_minio.rs`와 `crates/aip-service/tests/objects_probe_cli.rs`(`scripts/test-minio-object-storage.sh`, `AIP_MINIO_ONLY=probe`), fake-gcs-server에 대한 공식 Google SDK 어댑터 시험 `product/tests/google-storage-emulator.test.mjs`·`google_storage_emulator_test.py`. 모두 `object-storage.yml`에서 돈다. 에뮬레이터는 Google이 아니므로 실제 AWS/GCS의 IAM·CORS·STS·HMAC 동작은 이 점검을 계정이 있는 환경에서 실행해야 확인된다. MinIO는 `ListMultipartUploads`의 prefix 필터를 무시하고, 만료가 16분 미만인 access key를 만들 수 없으며(AWS STS도 최소 15분), 접두어 조건을 `s3:ListBucketMultipartUploads`에 지원하지 않는다. AWS도 이 작업에는 `s3:prefix` 조건을 지원하지 않으므로 접두어 한정 IAM을 쓰더라도 미완료 upload 목록은 버킷 전체가 보인다.

## SSE와 WebSocket

기존 `events.read/watch` polling을 유지하면서 같은 owner stream과 cursor를 push로 전달한다.

- SSE: `POST /events/subscribe`, Bearer, `Accept: text/event-stream`, JSON `{stream,after,contractFingerprint}`.
- WebSocket: `GET /events/socket`, 허용 Origin으로 upgrade. Bearer header가 있으면 첫 text frame은 구독 JSON이다. 브라우저는 첫 frame에 `{type:"auth",token}`, `{type:"authenticated"}` ACK 뒤 `{type:"subscribe",stream,after,contractFingerprint}`를 보낸다. 인증·구독 제한 시간은 합계 5초이고 frame 크기는 제한된다.

SDK의 `readSse(response,signal)`는 streaming UTF-8·multiline·cursor·취소를 처리하며 line/event 버퍼 상한을 적용한다. 소비자 코드가 연결 종료 뒤 마지막 event ID/cursor로 다시 구독해야 한다. `readSse`는 자동 재연결하지 않는다. 연결 종료 시 빈 줄로 끝나지 않은 프레임은 버리고, 취소 이후 버퍼에 남은 이벤트도 전달하지 않는다. WebSocket event helper는 canonical decimal 0~9223372036854775807 범위를 검사하고 직전 cursor+1이 아닌 이벤트(역순·중복·누락)와 잘못된 프레임을 오류로 종료한다. 잘못된 프레임은 lastCursor를 전진시키지 않는다. 오류 콜백 실행 전에 연결을 종료 상태로 표시하고, 노출된 native socket이 CLOSING/CLOSED이면 처리 중인 비동기 콜백이 끝나도 resume cursor를 전진시키지 않는다. 생성 중 취소된 연결도 인증 프레임을 보내지 않는다. 서버가 보존 범위를 벗어난 cursor에 대해 `WIRE.CURSOR_EXPIRED`를 error event로 보내면 소비자가 최신 상태를 다시 조회해야 한다. 서버는 poll마다 인증·배포·generation을 재검증하고 세션 만료나 폐기 시 연결을 끝낸다. 이벤트 조회용 DB 연결이나 배포 lock을 연결 수명 동안 잡고 있지 않는다. SSE·WebSocket 연결의 데이터 전달 기한은 설정 수명과 입장 시 확인한 토큰의 남은 수명 중 짧은 쪽이다. 개별 poll의 로컬 대기는 기존 요청 기한(5초) 이내로 제한하며, 연결 기한이 남아 있으면 poll 시간 초과를 `WIRE.DB_UNAVAILABLE`로 알리고 종료한다. 각 데이터 프레임의 전송은 남은 연결 기한과 5초 write 상한을 함께 적용한다. poll 중 SSE keepalive 및 WebSocket 제어 프레임을 처리하며, WebSocket 종료 시 진행 중 poll을 폐기한다. 인증 header 방식도 첫 구독 frame 대기를 5초로 제한한다. 준비된 tick이나 frame이 기한 타이머와 동시에 완료되더라도 기한 뒤 새 조회·구독 인증을 시작하지 않는다. 종료 알림은 best effort(프레임당 최대 250ms)이며 느린 연결에서는 생략되거나 일부만 전송될 수 있다. 이는 DB나 이미 전송된 데이터의 원격 취소를 보장하지 않는다. 재연결에는 마지막으로 소비한 cursor만 사용한다. 별도 opt-in TypeScript `consumeEventWebSocket` helper는 기존 event wire에 한해 명시적으로 선택된 최대 1~5회 전체 재연결과 50~5000ms 지수 backoff를 제공한다. 네트워크/일시적 DB·서버 admission 장애에만 이전 소비 cursor로 재연결하며, 처리 중인 callback의 효과가 불확정이면 중지한다. 만료 cursor·권한·인증 만료·계약/배포·프로토콜 오류는 typed terminal refusal로 전달한다. 자동 resync, 0/latest fallback, query digest resume, exactly-once 또는 기존 기본 동작 변경은 없다. 합성 peer와 mock 외에, worker가 켜진 실제 서비스(PostgreSQL 이벤트 저장소, Node worker, principal 폐기)를 상대로 한 통합 시험 `spikes/spike-v6-transport/tests/event_resume.rs`가 TypeScript와 Python 소비자를 같은 시나리오로 검증한다. 연결을 모두 끊고 새 연결을 거부하는 TCP 프록시를 두어 재연결 간격이 증가·상한을 지키는지, 끊긴 동안 발행된 이벤트가 중복·누락 없이 한 번씩 전달되는지, 재연결 예산(전체 N회) 소진 시 정확히 N번만 시도하고 `lastCursor`를 담은 terminal 오류로 끝나는지, 보존 범위 밖 cursor가 `WIRE.CURSOR_EXPIRED`로 거부되는지, principal 폐기 뒤 새 이벤트가 전달되지 않고 재연결도 거부되는지 확인한다. Python의 opt-in `events.consume_websocket`도 동일 event cursor wire, 기존 명시적 adapter 및 caller policy(1~5회 전체, 50~5000ms backoff), 같은 세션 세대/actor 및 기존 수명 상한을 사용한다. 정상/going-away closure만 None, retryable 전송 장애만 OSError, 권한/프로토콜/미분류 closure는 AipError라는 adapter의 명시적 추가 계약이 필요하다. 동기 callback 실패/awaitable은 재실행하지 않으며 typed terminal EventResumeError.last_cursor를 제공한다. 만료 cursor 자동 reset·query digest resume·기본 polling 변경·기본 의존성 추가는 없다. 위 통합 시험은 표준 라이브러리만 쓰는 테스트 전용 RFC 6455 adapter(`tests/fixtures/event-resume/ws_adapter.py`)로 실제 서버에 연결한다. 이 adapter는 제품 의존성이 아니다.

`WIRE.CURSOR_EXPIRED`에서 돌아오는 표준 절차는 `events.head(stream)`(`POST /events/head`, 본문 `{stream}`만, 호출자 자신의 stream의 최신 cursor를 문자열로 반환하며 발행된 적이 없으면 `"0"`)이다. 소비자는 head를 먼저 읽고, 애플리케이션 상태를 다시 조회한 뒤, head 이후부터 다시 구독한다. 두 읽기 사이에 커밋된 이벤트는 다시 전달될 수 있으므로 소비는 멱등이어야 한다. head는 선언된 stream과 호출자 principal 범위에서만 보이며 다른 owner의 cursor는 노출하지 않는다. TypeScript와 Python SDK 모두 `events.head`를 제공하고 PostgreSQL과 MySQL 저장소가 같은 계약을 따른다. TypeScript `connectEventWebSocket`은 세션 폐기 시 소켓을 종료 코드 1000으로 닫는다(브라우저와 Node에서 클라이언트가 보낼 수 없는 1008은 예외를 던져 터미널 결과 뒤에 핸들러 밖으로 새어 나갔다). Python 소비자는 재연결 중 `/session` 확인이 끊기거나 거부되어도(URLError/RemoteDisconnected) 일시적 네트워크 장애로 분류해 같은 예산 안에서 재시도한다.

실시간 구독에는 SEC-07 위임 헤더(`x-aip-on-behalf-of`)를 사용할 수 없다. 값이 올바른 위임 grant를 가리키더라도 SSE와 WebSocket 입구에서 일반 JSON `WIRE.FORBIDDEN`으로 거부한다(WS upgrade 전). 서버는 데이터가 있는 event page 또는 읽기 결과를 반환하기 전 기존 principal 결과 재검증과 활성 tenant 멤버십을 다시 확인한다. 이 확인은 조회용 DB lease 반환 뒤에 이루어지며, 거부된 page의 event/digest를 전달하지 않는다. 이 검사는 page 단위 반환 경계이며 각 frame 사이의 개별 재인증을 약속하지 않는다. 이미 보낸 데이터의 원격 취소나 정확히 한 번 소비를 보장하는 것은 아니다. 기존 owner stream 권한과 cursor 형식은 바뀌지 않는다.

SEC-07의 기존 위임 대상은 `/read`, `/apply`, `/extension`, `/jobs/enqueue`뿐이다. 헤더를 버리는 별도 실행 경로를 두지 않는다. operation stream·정상 preflight 요청의 실제 위임 헤더·정적 mount·object/RAG·`/session`의 위임 요청은 일반 wire `WIRE.FORBIDDEN`으로 거부한다. health/readiness/인증된 metrics scrape·서명 검증을 통과한 webhook·credential adapter 요청은 기존 HTTP 응답 형식으로 403과 같은 code를 반환하고, webhook enqueue·credential adapter 호출·`/session` 자동 provisioning을 하지 않는다. 기존 인증 없이 사용 가능한 probe/static 경로에 새 인증을 요구하지 않으며, 헤더가 없는 요청과 기존 REST/호환 계약의 별도 거부 규칙은 그대로다. CORS 허용 헤더에는 위임을 추가하지 않는다.

### 읽기 결과 구독

같은 입구(`POST /events/subscribe`, `GET /events/socket`)에 `stream` 대신 `query`를 주면 이벤트가 아니라 읽기 결과를 구독한다. 설계와 한계는 [H04 설계 메모](../plan-docs/backend-capability/h04-data-subscription-2026-10-13.md)에 있다.

```json
{"query":{"read":"Order","select":["id","paid"],"sort":[{"field":"id"}]},"contractFingerprint":"<64 hex>"}
```

- `query`는 `/read`의 요청 본문과 같고 `expose read`로 열린 것만 구독할 수 있다. `stream`·`after`와 함께 쓸 수 없고 `after`도 받지 않는다. 계약 밖 요청은 읽기와 같은 코드로 거부한다.
- 이벤트 payload는 `{"type":"snapshot","rows":[...]}`가 한 번, 이후 `{"type":"changed","rows":[...]}`다. 항상 결과 전체이고 직전에 보낸 것과 같으면 보내지 않는다. 클라이언트는 diff를 적용하지 않고 결과를 통째로 바꾼다. 재연결하면 새 snapshot부터 받는다. SSE `id`와 WebSocket `cursor`는 결과의 digest이며 재개용이 아니다.
- 재조회는 구독자의 세션으로 서버가 한다. 주체 재검증과 배포 fence를 먼저 통과해야 하고, 행·필드 정책은 읽기와 같다. 직접 읽기의 기존 SEC-07 no-subject 방어 gate도 read/aggregate root에 적용하고 조회 뒤 다시 확인하며, 구독에 위임을 추가하지 않는다(`delegation require`의 공식 범위는 transition/$create 유지). 다른 구성원의 행은 snapshot에 없고, 접근을 잃은 구독자는 `WIRE.UNAUTHENTICATED` 등의 오류 이벤트를 받고 연결이 끝난다.
- 이 프로세스에서 커밋된 쓰기(`/apply`, 쓰기 확장, durable job의 `ctx.data.apply`)는 100ms 안의 것을 모아 한 번 재조회한다. debounce 중 heartbeat 또는 WS 제어 프레임이 처리되어도 알려진 commit signal을 잃지 않으며, 주기적 재조회도 시작 시점까지 알려진 signal을 함께 처리한다. 재조회 중 발생한 commit은 다음 재조회 대상으로 남는다. 다른 인스턴스나 스크립트의 쓰기는 설정 `realtime.query_poll_ms`(기본 5000, 1~3600000)마다의 재조회가 찾는다. 연결 수·수명·heartbeat는 위 이벤트 구독과 같은 상한을 쓴다.
- TypeScript 생성 SDK의 `client.subscribeRead(query, signal?)`은 기존 SSE 읽기 구독을 사용하고 일반 `read`와 같은 생성 row descriptor로 전체 결과를 검증한다. 세션 교체 시 이전 구독을 취소하며 자동 재연결·캐시 저장·event cursor 재사용은 하지 않는다. 정상 snapshot/changed 수신 시 의존성 태그가 없으므로 현재 세션의 읽기 캐시를 보수적으로 전체 무효화한다(구독 결과를 캐시에 넣지 않으며 이전 in-flight 읽기의 저장도 차단). snapshot 없는 종료, 직전 digest 반복, 잘못된 digest/row는 protocol 오류로 처리하고 현재 세션의 캐시를 비운다. 취소된 이전 세션의 오류는 새 세션 캐시에 영향을 주지 않는다. 다시 호출하면 새 snapshot부터 받는다. 기존 `readSse`는 저수준 파서, `connectEventWebSocket`은 stream cursor 전용이며 변경하지 않는다. TypeScript 생성 SDK의 실험적 `subscribeReadWebSocket(query, { signal })`은 기존 browser first-frame auth와 query subscription wire를 사용하며, 일반 읽기와 같은 생성 row descriptor, 전체 snapshot/changed, digest 중복·순서 검사, 제한된 대기열·인증/세션 만료·세대 fence 및 캐시 무효화를 적용한다. event cursor나 원본 socket/임의 메시지 전송은 노출하지 않고, 다시 연결하면 새 snapshot이다. HTTP200 JSON admission 실패는 SSE에서도 명시적 false envelope만 typed refusal로 처리하며 JSON 성공은 구독 성공이 아니다. 고정 서버의 실제 PostgreSQL17.12·Node24 native WebSocket/Origin loopback 검증 및 mock·portable 증거가 있으며 실제 브라우저 실행, 최신 전체 서버 재빌드 및 정식 지원 판정은 별도다. Python 호출자 SDK는 일반 읽기와 관리 이벤트 HTTP polling과 별개로 실험적 동기 SSE 읽기 구독 helper `subscribe_read`를 제공한다. 명시적으로 고정한 계약 지문, 기본 HTTP transport, 앱 validator가 필요하고, 새 snapshot으로만 재연결하며 자동 retry/cursor resume은 없다. 세션 변경 후 이전 frame을 버리고, 취소는 동기 I/O 전후의 반복 경계에서 검사한다. loopback·portable 회귀 및 고정된 기존 서버 후보의 실제 PostgreSQL17.12 서명 bearer 구독과 권한·만료·배포 경계를 확인했으며 최신 전체 서버 재빌드와 정식 지원 판정은 별도다. Python 읽기 WebSocket helper `subscribe_read_websocket`은 호출자가 명시적으로 주입한 동기 adapter에만 의존한다(기본 패키지 stdlib-only 유지). adapter가 URL/Origin 보존, TLS 검증, redirect 거부, 할당 전 message 상한, 유한 I/O timeout을 책임지며 SDK는 기존 auth frame 및 query snapshot/changed·고정 지문·앱 validator·세대/만료 fence를 검증한다. 이벤트 cursor/자동 retry/원본 socket 노출은 없다. 기존에 설치된 테스트 전용 adapter와 고정 서버 PostgreSQL17.12의 실제 서명 bearer 검증 근거가 있으며, 기본 전송 제공이나 정식 지원 확장은 아니다.

브라우저는 제품 SDK의 `connectEventWebSocket`으로 직접 인증할 수 있다. 토큰을 URL query나 subprotocol에 넣지 않으며 별도 인증 gateway는 필수가 아니다. 외부 연결의 WSS 종료는 기존 TLS reverse proxy가 담당한다. SDK helper는 취소·세션 만료·마지막 cursor를 제공하며 재연결은 호출자가 결정한다. 조직 전체 broadcast나 record별 subscription ACL은 아직 별도 기능이다.

## 메시지 큐와 업무 effect

실제 선언 문법과 Node context 예제:

```aip
actor principal
operation job notify {
  input { text: Text }
  output { length: Int }
  allow actor != null
  access messages.notifications
  effect managed
  deadline 5s
  implementation "jobs.notify"
}
```

```js
export async function notify(input, ctx) {
  await ctx.messages.publish("notifications", {text:input.text}, "notify-v1");
  return {length:[...input.text].length};
}
```

Python도 `await ctx.messages.publish(queue,payload,key)`를 사용한다. 같은 run/effect key를 재실행하면 메시지와 journal을 같은 PostgreSQL transaction에서 한 번 기록한다. job 최종 성공과 모든 effect가 하나의 transaction이라는 뜻은 아니다. 서버가 선언한 queue만 노출하고 각 principal owner로 격리한다. 직접 client publish/consume은 각각 `messaging.client_publish`, `messaging.client_consume`을 서버에서 명시적으로 켜야 한다. 기본은 둘 다 false이며 job capability만으로 직접 접근을 열지 않는다. 직접 queue API는 job의 업무 `allow`를 대신 실행하지 않으므로 이를 켤 때 owner별 payload와 consumer 권한을 별도로 설계한다. `client_consume:true`인 서버의 consumer 예제:

```ts
const lease = await client.messages.claim({queue:"notifications",worker:"mailer",leaseMs:30000});
if (lease) {
  // 외부 메일 전송도 message.id를 이용해 멱등하게 구현한다.
  await client.messages.ack({queue:"notifications",lease});
}
```

ACK/NACK는 owner·queue·worker·epoch·token·lease 만료를 검사한다. at-least-once 전달이므로 consumer 부작용의 멱등성이 필요하다. 재시도·지연·TTL·DLQ·redrive와 페이지 cursor를 제공한다. payload의 문자열 값과 객체 키에 실제 U+0000은 허용하지 않는다(PostgreSQL jsonb 저장 불가); 문자 그대로의 이스케이프 문자열은 허용한다. payload는 최대 512KiB, DLQ 페이지 합계는 1MiB, owner live 메시지는 최대 1,000개·64MiB다. TTL 이후 idempotency 기록도 GC되므로 같은 key의 영구 중복 방지를 주장하지 않는다.

`messages.<queue>`가 있는 정의에만 테이블을 생성한다. 기존 배포에는 migrate plan/apply로 추가하며 마지막 queue capability를 제거할 때 테이블을 자동 삭제하지 않는다. 선택적 `external-brokers` 빌드는 Kafka/RabbitMQ relay와 inbound consumer를 제공한다. 서버 route가 owner·queue·topic/exchange를 결정하며, 확인된 발행 뒤 PostgreSQL lease를 ACK한다. 외부 broker와 DB의 원자적 commit은 보장하지 않으므로 안정 message ID로 소비자 멱등성을 구현한다. 설정과 장애 경계는 [BROKERS](BROKERS.md)를 따른다.

## Linux 격리와 JS/Python 의존성

`auto`는 macOS에서 `MacSandbox`(Seatbelt: 네트워크·파일 쓰기·`/Users` 등 사용자 디렉터리 읽기·프로세스 생성 거부), Linux에서 Bubblewrap을 선택하고 필요한 도구가 없으면 실행을 거부한다. Linux는 빈 mount namespace에 시스템 runtime·확장 폴더·지정한 dependency 디렉터리만 읽기 전용으로 노출한다. 네트워크와 PID namespace를 분리하고 private tmp를 사용한다. HOME 전체나 `/` mount는 거부한다. [Ubuntu CI의 Linux 격리 검사](https://github.com/winterholic/Application-Intent-Protocol/actions/runs/38133412454)에서 실제 읽기·쓰기·네트워크 경계와 Node/Python 의존성 import를 확인했다. 전체 transport와 core 회귀 검사는 [Verify workflow](https://github.com/winterholic/Application-Intent-Protocol/actions/workflows/verify.yml)에서 함께 실행한다.

확장을 사용하는 서버는 요청 수신 전에 실제 worker와 같은 runtime·sandbox·mount·환경 설정으로 `--version`을 실행한다. 실행 파일의 존재만 확인하는 대신 namespace 권한이나 runtime 실행 실패도 시작 시 거부한다. 검사는 재시도 없는 단일 5초 기동 예산으로 제한하고 stdout/stderr는 각각 최대 4KiB만 보관한다. 5초가 지나면 아직 회수하지 않은 leader가 소유한 process group과 부모 링크로 찾을 수 있는 자손에 종료를 요청하고 서비스 시작을 거부한다. Linux에서 cgroup을 설정하면 cgroup이 고아 자손까지 회수한다. 명시적 `Isolation::None`은 부모가 이미 끝나 부모 링크를 잃은 `setsid` 자손의 회수를 보장하지 않는다. 저장 PID/PGID는 leader 회수 뒤 신호에 재사용하지 않는다. 종료 요청 직후 커널 대기(D 상태) 프로세스가 사라졌다고 단정하지 않고 회수를 무기한 기다리지도 않는다. 이 5초는 제안한 운영 상한이며 지연의 근본 원인이나 실패율 개선을 입증한 측정값이 아니다. 이는 애플리케이션 확장의 모든 import나 외부 서비스 연결을 보증하는 readiness 검사는 아니다.

Linux 호스트는 Bubblewrap의 user namespace와 namespace 내부 초기화 권한을 허용해야 한다. Ubuntu 24.04 계열 CI에서 `loopback: Failed RTM_NEWADDR: Operation not permitted`로 실행이 종료되는 것을 확인했다. 필요한 AppArmor 프로필은 배포 관리자가 해당 Bubblewrap 실행 파일에 적용하며, AIP는 호스트의 전역 보안 정책을 자동 변경하지 않는다. CI는 배포판 바이너리의 별도 복사본에만 `userns` 프로필을 적용하고 전역 sysctl 제한을 유지한다. [Ubuntu 공식 user namespace 정책과 프로필 설명](https://documentation.ubuntu.com/release-notes/24.04/#unprivileged-user-namespace-restrictions)을 참고한다.

Python venv interpreter, 명시적 PYTHONPATH, Node extension 폴더의 node_modules를 사용한다. 패키지 설치는 배포 과정에서 한다. worker가 임의 패키지를 다운로드하지 않는다. AI/RAG용 파서·토크나이저·계산 라이브러리도 이 경로를 사용하고 외부 API는 이름 기반 `ctx.http` endpoint를 통한다. 모델 서버·vector DB URL이나 secret을 프론트 입력으로 받지 않는다. endpoint별 `allow_private_networks:true`로 MSA HTTPS 사설 주소를 명시적으로 허용할 수 있다. DNS 고정·TLS 검증·redirect/proxy 차단은 유지한다.

Linux의 선택적 `workers.cgroup_root`와 `workers.resource_limits`는 함께 설정한다. 예: `"cgroup_root":"/sys/fs/cgroup/aip.service/workers", "resource_limits":{"memory_bytes":268435456,"pids_max":64,"cpu_quota_micros":50000,"cpu_period_micros":100000}`. 운영자가 cpu/memory/pids controller를 활성화한 cgroup v2 subtree를 미리 위임해야 한다. worker는 exec 전에 leaf cgroup에 들어가며 `memory.max`, `pids.max`, `cpu.max`가 적용된다. 취소·종료는 해당 cgroup의 descendants를 함께 정리한다. 필요한 interface나 권한이 없으면 시작을 거부하고 전역 cgroup·sysctl을 자동 변경하지 않는다. [Linux cgroup workflow](../.github/workflows/cgroup.yml)가 실제 강제 제한을 검사한다.

macOS `MacSandbox`는 deny 목록 방식이라 시스템 경로 읽기는 열려 있고 Linux처럼 보이는 파일 집합을 제한하지는 않는다. `mac_net_deny`는 네트워크만 차단한다. Unix worker는 process group leader로 시작해 leader가 회수되기 전에 process group과 부모 링크로 찾을 수 있는 자손에 종료를 요청한다. `Isolation::None`과 `MacNetDeny`는 이미 부모 링크가 끊긴 detached 자손의 회수를 보장하지 않는다. Linux Bubblewrap의 PID namespace와 선택적 cgroup v2는 각각 namespace 종료와 cgroup kill로 추가 경계를 제공한다. cgroup 제한을 설정하면 macOS에서는 시작을 거부한다. worker는 신뢰한 서버 코드다. 의존성 전체 내용은 현재 implementation fingerprint에 들어가지 않으므로 immutable deployment와 lockfile을 사용한다. npm/pip 생태계의 모든 라이브러리 호환성이나 native GPU 사용을 보장하지 않는다.

이름 기반 corpus·embedding/answer provider, owner 격리·문서 분할·색인·검색·출처 반환을 제공하는 RAG 엔진은 [RAG](RAG.md)를 따른다. JS/TS·Python의 특수 파서나 모델은 custom provider/서버 bridge로 연결한다. 프론트에 모델 endpoint·credential·SQL 실행 권한을 주지 않는다.

## 발견과 의존성

인증된 `/capabilities` 응답의 `infrastructure`는 backend 선택, 전송 지원, 공개 URL prefix와 실행 한도를 설명한다. 서버 디렉터리·환경 변수·credential은 노출하지 않는다. 개별 호출의 권한·계약 검사는 계속 수행한다.

### 선택적 패키지 구조

원칙은 두 가지다. 기능의 **동작**은 AIP 선언(`access messages.<queue>`, `operation job` 등)과 서버 설정으로 켜고, 코어가 끌어오는 **외부 라이브러리**는 무거운 것만 옵트인 패키지로 둔다. 소비자는 패키지를 빌드에 포함하는 것으로 끝나며 어댑터 코드를 직접 쓰지 않는다. 권한·owner·route는 계속 서버가 결정한다.

| 기능 | 기본 빌드 | 선택 패키지 | 근거 |
| --- | --- | --- | --- |
| PostgreSQL 저장, 큐, job, 파일(bytea), rate limit, RAG 색인 | 포함 (tokio-postgres) | 없음. 추가 라이브러리가 없어 분리하지 않는다. | `crates/aip-execution/Cargo.toml` |
| local·S3 호환·`gcs_hmac` 객체 저장소 | 포함. `reqwest`·`hmac`·`sha2`만 사용하고 클라우드 SDK는 쓰지 않는다. | 없음. `objects.kind` 설정으로만 선택한다. | `objects.rs`, `gcs.rs` |
| 외부 HTTP 연동, JWKS 인증 | 포함 (`reqwest` rustls, `jsonwebtoken`) | 없음. 서버 계약의 필수 경로다. | `aip-auth`, `integrations` |
| Kafka·RabbitMQ relay와 inbound | **제외** | Cargo feature `external-brokers` (`lapin`, `rdkafka`, C++ librdkafka cmake 빌드) | `aip-execution/Cargo.toml`, `aip-service/Cargo.toml`, `aip-cli/Cargo.toml` |
| MySQL 8.4 채택·읽기·쓰기·관리 job/이벤트/메시지/파일, MariaDB 제한된 store/catalog | 기본 빌드에서 **제외** | Cargo feature `mysql` (optional `mysql_async`, rustls; MIT OR Apache-2.0). RC31 [실DB 계약](https://github.com/winterholic/Application-Intent-Protocol/actions/runs/51270011602/job/158372294170)의 MySQL HTTP와 관리형 저장소 시험 통과. MariaDB 전체 serve/adopt는 거부; DB fence/job/auth store만 별도 시험. RAG·objects·broker·realtime push 및 기타 미지원 범위는 [adapter 범위표](../plan-docs/porting/MYSQL-ADAPTER-CONTRACT.md), 정식 지원 정책은 [SUPPORT](SUPPORT.md) 참조 | `crates/aip-migrate/Cargo.toml` → `aip-service/Cargo.toml` → `aip-cli/Cargo.toml` |
| 기존 PoC runtime (`aip run/migrate/rekey/token`, `diff --against deployed`: `axum`, `deadpool-postgres`, `chrono-tz`, `aes-gcm`) | **제외** | Cargo feature `poc-runtime` (`aip-cli`). 제품 경로 `aip service`는 쓰지 않는다. | `aip-cli/Cargo.toml`, [설계](../plan-docs/backend-capability/optional-runtime-package.md) |
| GCS ADC 어댑터 (Node/Python) | 제외 | `product/providers/`. 소비자 서버 프로젝트가 `@google-cloud/storage` 또는 `google-cloud-storage`를 직접 설치한다. | [providers](providers/README.md) |
| JS/TS SDK `@aip/sdk` | 런타임 의존성 없음 | 없음 | `product/tools/build-sdk.mjs`의 package.json |
| W3C `traceparent` 수신·전파 | 포함. 헤더 파싱과 task-local뿐이라 의존성이 늘지 않는다. | 없음 | `crates/aip-execution/src/trace_context.rs` |
| OpenTelemetry exporter (OTLP/HTTP) | 포함. 별도 무거운 SDK 대신 기존 `reqwest` 기반 OTLP/HTTP JSON v1 규격으로 구현. 기본 off. | 없음. `otlp` 설정으로 활성화. | `engine/aip-transport/src/otlp.rs` |

`aip-cli`의 의존 crate 수는 기본 빌드 293개, `external-brokers` 392개, `poc-runtime` 358개, 둘 다 켜면 450개다(`cargo tree -p aip-cli --locked -e normal --prefix none --features <목록> | sort -u | wc -l`, 2026-10-13 측정). 기본 빌드에는 mysql 의존성이 전혀 포함되지 않는다(`cargo tree -p aip-cli -e normal | grep -i mysql` 0건).

Python 공급 경로도 같은 구조다. 호출자 SDK는 TypeScript `@aip/sdk`와 별도 Python SDK wheel(`application-intent-protocol-sdk`, import `aip_sdk`)이다. 실제 로컬 wheel 설치·소비 경로는 [SDK](SDK.md)와 [DX-08 검증](../plan-docs/backend-capability/dx08-native-author-acceptance-2026-12-25.md)을 참조한다. 공개 registry 배포나 정식 지원 확대를 뜻하지 않는다. Python은 서버 extension 언어이고, 그 worker 스크립트(`engine/aip-worker/workers/worker.py`)는 `asyncio`, `json` 등 표준 라이브러리만 쓰며 Rust 바이너리에 포함된다. extension이 필요로 하는 서드파티 패키지는 배포자가 venv에 설치하고 `workers.runtime_executable`, `workers.environment`의 `PYTHONPATH`, `read_only_paths`로 지정한다. 선택 어댑터(`product/providers/google_storage.py`)는 공식 SDK를 호출 시점에 import하며 없으면 `PROVIDER_PACKAGE_MISSING`이다. worker 자체의 실행 의존성은 호출자 SDK wheel과 별개이며, adapter extras가 자동 설치되는 계약은 아니다.

### DB 어댑터 선택 구조와 PostgreSQL 분리 제안

Spring처럼 PostgreSQL과 MySQL 모두 선택한 라이브러리 의존성으로 붙이는 구조로 점진적 이행을 계획한다. 현재는 PostgreSQL이 기본 빌드에 포함되어 있으나, 향후 `postgres` feature(`tokio-postgres` 의존성 분리)로 감싸고 드라이버를 완전히 대칭적인 선택 구조로 전환하는 방안을 제안한다. 기존 프로덕션 테스트 300여 개의 안정성을 고려하여 대규모 PG 분리는 이번에 강행하지 않고 제안 상태로 유지하며, MySQL 어댑터의 실DB 계약 안착 후 진행한다. 어댑터가 지원하지 않는 기능은 `aip service preflight --adapter <postgres|mysql|mariadb>`가 정의와 설정만으로 시작 전에 같은 코드로 알리고, 두 어댑터의 결과 차이는 [LIMITS E12](LIMITS.md#e12-db-어댑터-간-차이)에 있다.

### 배포 전 사전 검사 (`aip service preflight`)

정의가 맞아도 서버가 시작하지 못하거나, 시작은 하지만 어떤 경로가 첫 요청에서 `WIRE.NOT_AVAILABLE`로 거부되는 경우가 있다(예: durable job을 선언했는데 `workers`가 없다). `aip service preflight FILE [--config service.json] [--adapter postgres|mysql|mariadb] [--live]`는 그런 오류를 작성·배포 준비 단계에서 하나의 문서(`aip-preflight/1`)로 보여 준다. `aip service check`의 의미와 출력은 바뀌지 않았고 `preflight`는 별도 명령이다.

- 출력은 항상 stdout의 JSON이다. 막는 문제가 없으면 종료 코드 0, 하나라도 있으면 1이다(`ok`와 `blocking`이 같은 말을 한다). 정의 오류, 설정 오류, 어댑터 미지원, 빌드 미포함은 하나씩 멈추지 않고 한 번에 모아 낸다.
- 설정을 정상적으로 읽으면 추가적인 `effectiveConfig` (`aip-effective-config/1`)에 허용 목록 기반의 최종 운영 설정과 출처를 표시한다. 각 값의 `source`는 `default`, `explicit`, `explicit-null`, `derived` 중 하나다. `sections`는 객체 생략·명시적 null·객체 지정의 차이를 보존한다. `limits`의 null은 기본값 상속, `rate_limit`과 `socketio`의 null은 비활성화, `retention.events_days`의 null은 별도 일수 제한 없음, `job_pools`의 객체는 전체 queue pool 설정 교체다. 실시간 슬롯은 연결 제한과 합성된 상한이며, job pool 슬롯 수는 `limits.jobs` 또는 명시된 pool 합계를 나타낸다. `jobPolicy`는 기본 retry 정책과 배열 인덱스별 override 출처를 표시한다(임의의 operation 이름은 출력하지 않는다). 객체 저장 설정에는 `objects.enabled`, 고정 provider 종류(`local`, `s3`, `gcs_hmac`), 각 owner의 `max_total_bytes`와 `max_objects` 및 local의 `max_bytes`만 표시한다. 객체 생략 또는 null은 비활성화로 구분하고 비활성 설정의 종류·quota는 출력하지 않는다. 경로·endpoint·bucket·region·키/환경 변수 이름은 표시하지 않으며 remote quota는 정적 설정값이지 실제 저장 크기 확인이 아니다. 이는 정적 설정 해석 결과이지 기동 성공 또는 현재 가용량의 증거가 아니다. local 객체 저장 설정은 offline/live preflight에서 quota와 로컬 경로·기존 lock의 읽기 전용 형식을 검사한다. 디렉터리 생성·권한 변경·lock 초기화는 실제 serve에서만 수행한다. `LOCAL_OBJECT_READINESS_NOT_CHECKED` 경고는 실제 쓰기 가능 여부를 확인하지 않았다는 뜻이며, 외부 provider 연결 여부를 검증한 결과도 아니다. 인증·시크릿·환경 변수 값/이름·URL·경로·임의의 pool 이름은 이 출력에서 제외한다. 설정을 읽지 못했거나 `--config`가 없으면 이 필드는 없다. 같은 출력의 `effectiveConfig.interpretation`(`aip-config-interpretation/1`)은 모든 키의 생략·명시한 값·`null`의 뜻, 병합 규칙, 범위와 보안 하한을 정한 [설정 해석 규칙](CONFIG-INTERPRETATION.md)을 키별로 덧붙이고, `rate_limit: null`처럼 기본으로 켜진 안전장치를 명시한 설정이 끈 경우를 `safetyDefaultsDisabled`에 "safe default disabled"로 표시한다. `config-diff`는 이 객체를 비교하지 않는다.
- `effectiveConfig.defaultsContract`는 `aip-service-defaults/1`에 고정한 1.0 운영 기본값과 현재 해석기의 호환성을 비교한다. 생략, Socket.IO 활성화, 명시적 null, 부분 재정의 및 pool 교체의 고정 reference profile을 실제 typed loader로 읽는다. `compatible`은 이 제한된 기준에 일치함을 뜻하고, `drift`는 변경된 profile과 경로를 표시한다(실제 값이나 비밀은 출력하지 않는다). `unavailable`은 기준을 읽지 못했다는 뜻이다. 사용자 override가 기준값과 달라도 호환성 오류가 아니다. 새 기본값을 도입할 때 기존 기준을 몰래 덮어쓰지 않고 영향 검토와 호환성 계획을 먼저 정한다. 이 비교는 운영 설정의 자동 변환 또는 인증 정책 버전 선택이 아니다.
- 서비스 설정 JSON의 같은 객체 안에서 중복 키(자유형 map 및 중첩 입력 포함)는 거부한다. JSON escape를 해제하면 같은 이름인 키도 중복이며, 중복 키나 값은 오류에 출력하지 않는다.
- `--config`가 없으면 정의와 어댑터만 본다. 이때 설정이 필요한 기능은 `ready`가 아니라 `declared`로 표시하고 `activatable`은 `null`이다. 설정을 읽지 않고 준비됐다고 말하지 않기 위해서다.
- `--live`는 대상 환경만 아는 것을 읽기 전용으로 확인한다: 이 호스트의 worker 실행기(격리 도구와 node/python 런타임), PostgreSQL 연결과 배포 marker(`serve`의 기동 검사와 같은 함수), 정의가 바뀌었을 때 `migrate`가 만들 계획의 digest·단계 수·차단 여부, `compatibility` manifest와 marker의 일치. 정의가 바뀐 경우 `Int` 범위가 새로 생기거나 바뀐 필드마다 범위 밖에 있는 기존 행 수(`live.rangeCheck`)를 세어 `RANGE_EXISTING_ROWS` 경고로 알린다(범위는 새 쓰기의 규칙이라 `migrate`는 이 행들을 검사하지 않는다). DB 주소와 비밀 값은 출력하지 않는다. MySQL은 `adopt-external`의 계획 출력이 같은 역할이라 live 확인을 하지 않고 `checked:false`로 알린다.
- 기능마다 `status`(`ready`·`blocked`·`declared`·`unused`), `adapterSupported`, `builtIn`(cargo feature), `requires`(설정 키와 외부 인프라), `activatable`, `unmet`(코드, 메시지, 해결 방향), `support`(SUPPORT.md 행 번호와 분류: `supported`·`conditional`·`excluded`·`not-classified`)이 있다. `not-classified`는 SUPPORT.md가 그 기능을 따로 다루지 않는다는 뜻이며 지원한다는 뜻이 아니다.
- 한 출처: 정의가 쓰는 기능의 어댑터 지원은 공개 기능 레지스트리(`aip service catalog --public`의 `featureCatalog`, `engine/aip-codegen/src/public_catalog.rs`)를, 운영 설정 섹션의 어댑터 지원과 거부 문구는 `crates/aip-service/src/preflight.rs`의 `SECTIONS` 표를 쓴다. `serve`(PostgreSQL), MySQL의 `serve`, 암호화 필드 거부는 이 표를 그대로 읽으므로 사전 검사와 기동이 같은 코드(`PRIVACY_UNSUPPORTED`, `CREDENTIALS_UNSUPPORTED`, `ENCRYPTION_ADAPTER_UNSUPPORTED`, `DB_ADAPTER_UNSUPPORTED` 등)를 낸다. 표의 SUPPORT.md 분류는 단위 시험이 `product/SUPPORT.md`의 행과 대조한다.
- 사전 검사가 재현하는 기동 검사: 어댑터와 cargo feature, 트리거(schedule·webhook·outbox)·job 정책·file policy·file scan·job pool 설정(`aip-service`가 만드는 객체와 서버 `listen`의 정적 검증을 같은 함수로), 예약 경로 목록(`RESERVED_ROUTES`), 암호화 설정, 정의의 `http.<name>`·`model.<name>` grant와 `workers.integrations`·`models`의 이름 일치, `workers`와 그 디렉터리, SDK(TypeScript·Python) 생성 가능 여부, PostgreSQL 관리형 init 호환성.
- `serve`는 막지 않지만 사전 검사가 막는 구성(job 또는 worker 구현을 선언했는데 `workers`가 없음)은 서버가 시작한 뒤 stderr에 `{"event":"startup_warning","level":"warn","code":"WORKERS_REQUIRED",...}` 한 줄을 남긴다. stdout의 첫 줄은 그대로 `listening` 이벤트이고, 시작을 거부할 때의 stderr는 오류 한 줄 그대로다.
- 실제 구성 모드의 요구 사항: `config.observability.requires.infrastructure`는 OTLP만 설정하면 collector, metrics만 설정하면 scrape token, 둘 다 설정하면 둘 다 표시한다. `config.rag`는 embedding provider를 설정한 비어 있지 않은 검색 전용 corpus에 answer provider를 설정하거나 참조하지 않았으면 embedding provider만 필요하다고 표시한다. 이 표시는 설정에서 선택한 기능의 정적 요구 사항이며 provider 연결 또는 준비 상태를 증명하지 않는다.
- 하지 않는 것: 운영 인프라 테이블(rate limit, outbox, audit, privacy, 객체 ledger)이 만들어져 있는지는 보지 않는다. `serve`는 권한이 있으면 만들고 없으면 거부하며, `aip service provision`이 같은 일을 한다. 외부 IdP, S3/GCS, broker, Redis/Mongo의 실제 접속도 확인하지 않는다.

### OpenTelemetry (OTLP/HTTP) exporter

무거운 서드파티 SDK 대신 표준 `reqwest` 기반의 OTLP/HTTP JSON v1 프로토콜(`/v1/traces`, `/v1/metrics`)로 구현했다. `otlp` 설정이 없으면 꺼져 있으며(단일 `Option` 검사로 비용 없음), 설정 시 활성화된다.
- 설정: `{"otlp":{"endpoint":"http://collector:4318","headers":{},"timeout_ms":5000}}`.
- 전송: 요청 처리 루프를 차단하지 않도록 bounded mpsc queue(4096)와 백그라운드 tokio worker를 통해 비동기 배치 전송한다. 큐가 가득 차면 span을 버리고 카운트를 집계하여 응답 지연을 방지한다.
- 큐가 닫혔거나 가득 차면 `aip_otlp_spans_dropped_total`, 전송 오류 또는 HTTP non-2xx 응답은 `aip_otlp_export_failures_total`로 집계한다. Collector의 2xx 응답도 최대 64KiB의 확인 본문을 검사한다. `partialSuccess`에서 거부된 span/data point가 있거나 확인 본문이 잘못됐으면 실패 배치로 집계한다. 거부 수가 없는 경고와 기존 빈 2xx 응답은 허용한다. 이는 `aip_otlp_export_failures_total` 합계와 `aip_otlp_signal_export_failures_total`의 `signal="traces"` 및 `signal="metrics"` 개별 counter에 반영된다. 실패한 배치를 자동 재시도하지 않고 Collector 확인 본문을 로그에 넣지 않는다. 수집기 URL의 userinfo·query·fragment, 잘못된/중복 헤더 및 transport framing 헤더는 거부하고 redirect를 따라가지 않는다. HTTP collector는 신뢰한 내부망에서만 쓰고 외부 collector에는 HTTPS를 사용한다.
- metric counter family별 distinct label tuple은 4096개와 overflow 집계 한 개로, operation/job histogram 이름은 각각 256개와 overflow 집계 한 개로 제한한다. 미등록 wire code는 `unknown`이다. overflow가 나타나면 개별 route/status/code별 분석이 불완전할 수 있다. [운영 지표 및 장애 대응](OPERATIONS-RUNBOOK.md)을 참조한다.
- span 원천: `Trace::drop`에서 끝난 HTTP 요청 span(`HTTP <route>`, SERVER)과 durable job 완료/취소 시의 job span(`JOB <operation>`, INTERNAL)을 생성한다. job 단계 안에서 worker가 요청한 관리형 효과(읽기·집계·apply·create·messages·files·events·http)는 그 단계 span의 자식 `EFFECT <kind>` span으로 나온다. `http` 효과 안에서 외부 provider로 나가는 요청 구간은 다시 그 효과 span의 자식 `HTTP provider` span(CLIENT)으로 나와, DB 장부·권한 확인 시간과 provider 응답 시간을 구분한다. 연결된 provider 응답이 없는 거부(열린 circuit 등)도 안정 코드를 가진 span 하나로 남는다. journal 재생은 provider에 가지 않으므로 이 span이 없다. Redis·Mongo native store 호출은 MySQL 기능 경로에만 있다. 그 경로의 job도 `otlp`가 설정되면 같은 모양으로 `JOB <operation>`, `EFFECT <kind>`(`kind`는 위 목록에 `mongo`·`redis`가 더해진다), `HTTP provider` span을 내보내고, native store 호출은 그 효과 span의 자식 `STORE redis`·`STORE mongo` span(CLIENT)으로 나와 DB 장부 시간과 store 응답 시간을 구분한다. `STORE` span의 속성은 `job.id`, `job.depth`, `aip.effect.kind`(`redis`·`mongo`), `aip.store.mode`(`read`·`write`), 선언된 이름일 때만 `aip.effect.name`, 실패 시 `aip.code`뿐이다. Redis는 정확히 선언된 key 또는 그 key를 허용한 선언 패턴(`redis "ext:cache:*"`의 `ext:cache:*`)을, Mongo는 선언된 collection 이름을 쓰며, 실제 key·filter·document·명령 인자·주소·driver 오류 문구는 붙지 않는다. worker 경계에서 거부된 호출(선언하지 않은 key)은 host와 store에 닿지 않으므로 효과·`STORE` span 없이 job span의 `aip.code`(`WIRE.ACCESS_NOT_DECLARED`)로만 보인다. 중첩 job 단계는 기존 `JOB` span을 쓴다. MySQL 경로의 중첩 job 단계는 아직 자기 `JOB` span과 부모 관계를 만들지 않고 호출하는 job의 span 아래 평평하게 나온다. job span의 상태는 그 attempt의 결과(`SUCCEEDED`·`RETRY`·`FAILED`)이며 정산을 확인하지 못했을 때는 `UNSETTLED`와 정산 코드다. `otlp`가 없으면 두 경로 모두 아무 span도 만들지 않는다.
- durable job trace 연결: HTTP 요청 시 수신된 W3C `traceparent`의 trace_id가 durable job enqueue 시 `aip_jobs.trace_id`에 저장되어 실행 attempt·retry 전반에 보존되며, HTTP 요청과 durable job run이 동일한 trace로 연결된다.
- 민감값 배제: span 속성에는 `http.method`, `http.route`, `http.status_code`, `job.operation`, `job.id`, `job.epoch`, `job.state`, `aip.code`, 효과 span의 `job.depth`, `aip.effect.kind`(고정 목록, 그 밖은 `other`), `aip.effect.name`(정의가 선언한 capability 이름일 때만), `HTTP provider` span의 `aip.provider.mode`(`call`·`webhook`)만 들어가며 토큰·쿼리·payload·멱등 키·파일/이벤트 이름·provider URL과 응답 문구는 제외된다.

패키지가 없는데 설정이 그 기능을 쓰면 **기동 시점**에 거부한다. 기본 빌드에서 `broker` 설정을 주면 DB 접속 전에 `BROKER_FEATURE_DISABLED`로 종료한다(`require_built_features`, `broker_config_is_rejected_when_the_feature_is_not_built` 테스트). 마찬가지로 `mysql` feature 없이 `database_adapter: "mysql"`이나 환경변수 `database_adapter_env` 또는 MySQL/MariaDB URL을 설정하면 DB 접속 시도 전에 `DB_ADAPTER_FEATURE_DISABLED`로 즉시 거부한다(`mysql_config_is_rejected_when_the_feature_is_not_built`, `mysql_scheme_in_url_is_rejected_when_the_feature_is_not_built` 테스트). `mysql` feature build는 MySQL 8.4 기존 업무 schema의 introspect/adopt 및 지원되는 read/write/job 경로를 제공한다. RAG·object storage·broker·realtime push 등 미지원 기능은 별도 gate로 거부하며 PostgreSQL과 전 기능 동등성을 보장하지 않는다. URL 비밀번호는 오류에 넣지 않는다. PoC runtime 명령도 기본 빌드에서는 `RUNTIME_FEATURE_DISABLED`와 재빌드 명령을 출력하고 종료 코드 1이다(`crates/aip-cli/tests/runtime_disabled.rs`). 선택 패키지를 추가하는 기준은 새 외부 C/C++ 빌드 의존성이나 큰 전이 의존성을 끌어오는지다. PostgreSQL과 이미 포함된 crate만으로 구현되는 기능은 feature로 나누지 않고 서버 설정으로 켠다.

새 직접 의존성의 로컬 Cargo package metadata를 확인했다: `tokio-tungstenite 0.30.0`은 MIT, `futures-util 0.3.34`와 `libc 0.2.189`는 MIT OR Apache-2.0이다. 선택 broker 의존성의 locked metadata는 `lapin 4.12.1`, `rdkafka 0.39.0`, `rdkafka-sys 4.10.0+2.12.1`이 MIT이며 `cmake 0.1.58`은 MIT OR Apache-2.0이다. 전체 transitive 의존성의 별도 특허 검토를 끝냈다는 뜻은 아니다.

## 스트리밍과 model 호출의 저장소

`operation stream`은 새 영구 상태를 만들지 않는다. outbound stream(`access http.<name>`)과 model 호출(`access model.<name>`)이 있는 서버는 기동할 때 infrastructure schema에 두 표를 설치하거나, 미리 `provision`된 표를 받아들인다(deployment fence 필요).

| 표 | 내용 |
| --- | --- |
| `aip_stream_effects` | outbound stream 한 호출당 한 행: `PENDING`(provider 호출 전에 커밋), `SUCCEEDED`, `FAILED`(확실한 미전송), `UNKNOWN`. key는 actor·operation·endpoint·호출자 key의 해시 |
| `aip_model_usage` | `(owner, model, window_start)`별 `charged_tokens`, `input_tokens`, `output_tokens`, `calls`. 예약과 정산이 같은 행을 갱신한다 |

stream 서버 옵션(`recheck_interval` 1초, `keepalive_interval` 15초, `write_timeout` 5초)은 현재 코드 기본값이며 서비스 설정 파일로는 노출하지 않았다. 설정은 [관리형 실행](MANAGED-EXECUTION.md#스트리밍-operation-outbound-stream-model-호출)의 `integrations[].stream`과 `models[]`다.

## 확인된 미해결 운영 경계

다중 프로세스 schema 분리, 운영 tracing/metrics, tenant 전체 broadcast는 후속 검증·구현 대상이다. S3 owner quota와 만료 정리는 [위](#파일과-대용량-객체) 장부로 구현했고 실제 MinIO(TLS)로 검증했으며, AWS·GCS 실계정 검증은 미실행이다. 현재 동시 quota·lease 경쟁·부분 요청 disconnect·느린 WebSocket 소비자·pool 취소를 검사하지만, 실제 운영 트래픽의 장시간 부하나 가용성 SLO를 보증하지 않는다. 기존 HTTP listener는 loopback TLS reverse proxy 뒤에 두는 모델을 유지한다.

참고한 공식 자료: [Bubblewrap README](https://github.com/containers/bubblewrap/blob/main/README.md), [AWS multipart 의미와 수명 주기](https://docs.aws.amazon.com/AmazonS3/latest/userguide/mpuoverview.html). 타 프로젝트 소스를 복사하지 않았으며 Bubblewrap은 배포 환경의 별도 도구로 실행한다.

Local object transfer candidate: upload body reads/channel sends and download body reads/socket writes use the shorter of the per-I/O limit and remaining session lifetime. Principal checks reject expiry before and after the database round trip. A partial download does not send a successful chunk terminator; partial staging is discarded. This does not cancel already admitted blocking filesystem commits or retract bytes already sent. Media metadata shares the existing bare type/subtype validator; it does not verify file contents.

S3/GCS XML transport candidate: server-side signed requests disable implicit HTTP retries, redirects and decompression, and transport errors exclude request URLs. Listing refuses a non-advancing continuation; the scheduled scan also detects token cycles within a single bounded tick before applying the repeated page. Cross-tick multi-token cycles are not tracked persistently. These protections do not establish remote exactly-once or live AWS/GCS interoperability.
