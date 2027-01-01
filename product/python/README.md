# AIP Python SDK

Python caller SDK for [Application Intent Protocol](https://github.com/winterholic/Application-Intent-Protocol) services.

Application Intent Protocol(AIP) 서비스를 호출하는 Python SDK입니다. 표준 라이브러리만 쓰며 Python 3.9 이상에서 동작합니다. 서버가 최종 권한을 가지고, 이 SDK는 배포된 계약이 노출한 읽기, 전이, 묶음 쓰기, operation, job만 표현합니다.

## 설치

배포 이름과 import 이름은 다릅니다. 1.0.0 공개 전에는 registry에 공개되지 않았으므로 빌드에서 제공하는 wheel을 가상환경에 설치합니다(설치 안내는 저장소의 `product/INSTALL.md`). 배포 이름은 잠정입니다.

```sh
python -m pip install --no-index --no-deps ./application_intent_protocol_sdk-1.0.0-py3-none-any.whl
```

```python
import aip_sdk  # import 이름은 배포 이름과 무관하게 aip_sdk
```

## 사용

```python
from aip_sdk import AipError, WriteUnsettled, connect
import binding  # aip service gen --lang python app.aip --out binding.py

# Python 생성 binding의 CONTRACT_FINGERPRINT를 고정한다.
client = connect("https://api.example.com", access_token, binding.CONTRACT_FINGERPRINT)
rows = client.read({"read": "Event", "select": ["id", "checked"]})
```

`connect(..., timeout=30.0)`의 timeout은 초 단위 I/O 제한입니다. 일반 HTTP 요청과
스트리밍 및 명시적 계약 공존 읽기 클라이언트에 동일하게 적용됩니다.
유한한 양의 `int` 또는 `float`만 허용하며 플랫폼의 `threading.TIMEOUT_MAX`를
초과할 수 없습니다. `None`, 불리언, 0, 음수, NaN, 무한대 및 상한 초과는
클라이언트 생성 시 `WIRE.BAD_VALUE`로 거부됩니다. 요청 전체의 마감 시간은 아닙니다.

`aip service gen --lang python`으로 만든 binding은 읽기 질의, 쓰기 입력과 결과를 TypedDict로 타입 검사합니다.
현재 설치 wheel을 사용한 `mypy --strict` 검증은 통과했습니다. 다만 pyright 1.1.414 strict는
기존 생성 binding의 SDK 내부 helper import를 `reportPrivateUsage`로 거절하는 알려진 문제가 있으며,
필수 pyright 검증은 아직 FAIL입니다(저장소의 `product/tests/python-type-rejection.test.mjs`,
`plan-docs/1.0-product-standard/evidence/SDK-strict-installed-python-2026-12-31.md` 참고).
검사기 오류를 무시하도록 설정하는 방법을 공식적으로 권장하지 않습니다.
쓰기는 값으로 결과를 돌려주며 `ok`로 좁힙니다.

```python
import binding
from aip_sdk import WriteUnsettled

rows = binding.read_event(client, {"read": "Event", "select": ["id", "title"], "limit": 10})
try:
    result = binding.apply_event_mark(client, {"ids": [binding.EventId("11")]}, key="mark-11")
except WriteUnsettled as pending:  # 커밋 여부를 확인하지 못함: 같은 key로 다시 보낸다
    result = binding.apply_event_mark(client, {"ids": [binding.EventId("11")]}, key=pending.key)
if result["ok"] is True:
    print(result["changed"])
else:
    print(result["code"], result.get("retry"))
```

### 일반 standalone 집계: 생성된 타입 사용

설치한 `aip_sdk`를 쓰는 별도 client 프로젝트에서 같은 정의와 ID wire로 전체 binding과 선택적 집계 helper를 생성합니다. `--binding-import`는 파일 경로가 아니라 실제 Python import 모듈 이름입니다. 두 파일을 같은 client 작업 디렉터리에 둡니다.

```sh
aip service gen app.aip --wire decimal --lang python --out binding.py
aip service gen app.aip --wire decimal --lang python --aggregate-requests --binding-import binding --out aggregates.py
```

정의에 `Measurement.completedCount` standalone Int 집계와 필수 `stationId: Station.Id` 입력이 선언된 경우 별도 요청 타입이나 cast가 필요하지 않습니다.

```python
from aip_sdk import connect
import binding
from aggregates import aggregate_integer

client = connect("https://api.example.com", access_token, binding.CONTRACT_FINGERPRINT)
completed = aggregate_integer(client, {"aggregate": "Measurement.completedCount", "input": {"stationId": binding.StationId("1")}})
```

`aggregate_decimal`은 선언된 Decimal 집계에만 생성되며 정확한 문자열을 돌려줍니다. 새로 생성한 Python integer helper는 선언된 non-null count/countDistinct가 0 이상의 정수인지, signed sum이 null이 아닌 정수인지 확인합니다. 빈 집합의 성공 count/sum은 0이며 signed sum은 음수도 가능합니다. 기존 반환 타입과 동적 `Client.aggregate`의 동작은 그대로입니다. 두 생성 파일의 기존 계약 지문을 확인하고 기존 SDK 호출에 위임합니다. 서버의 실제 권한·값 범위·필터 상한 검증은 그대로입니다. helper가 없는 기존 binding과 SDK도 변경 없이 사용할 수 있습니다.

### 일반 create: Time/Url 및 DB 기본값 생략

배포된 정의에 기존 ordinary `expose create`가 있고, 현재 고정 binding이 표현하지 못하는 Time/Url 또는 non-null `default database` 필드가 있다면 별도 client 작업 디렉터리에 선택적 write helper를 생성합니다. 두 파일은 같은 정의와 ID wire를 사용하고, `--binding-import`에는 파일 경로가 아닌 Python import 모듈 이름을 지정합니다(아래 decimal 예시).

```sh
aip service gen app.aip --wire decimal --lang python --out binding.py
aip service gen app.aip --wire decimal --lang python --write-requests --binding-import binding --out writes.py
```

예시 정의에서 `Ticket.title: Text`, `Ticket.priority: Int default database`와 `Draft.title`, `Draft.owner: Editor`, `Draft.occurred: Time`, `Draft.link: Url`이 ordinary create에 노출되었다면 별도 요청 타입이나 cast 없이 다음처럼 씁니다. `access_token`은 기존 앱의 실제 액세스 토큰입니다.

```python
from aip_sdk import connect
import binding
from writes import create_ordinary

client = connect("https://api.example.com", access_token, binding.CONTRACT_FINGERPRINT)
owner = binding.EditorId("1")
ticket = create_ordinary(client, {"create": "Ticket", "values": {"title": "Example"}}, key="ticket-example")
draft = create_ordinary(client, {
    "create": "Draft", "values": {"title": "Reference", "owner": owner, "occurred": "2026-12-31T03:00:00Z", "link": "https://example.test/reference"},
}, key="draft-example")
```

`priority` 생략은 채택한 DB에 실제로 존재하는 선언된 기본값을 적용할 수 있게 하며, 명시적 None과 다릅니다. Time/Url은 기존 문자열 wire를 사용합니다. 키는 동일 논리 요청의 재전송에 동일하게 유지합니다. helper는 binding 지문을 확인하고 동일한 기존 atomic create 요청을 보내며, 선언된 생성 ID 타입까지 확인한 뒤에만 키를 확정합니다. Id는 선택한 ID wire, Uuid는 UUID 문자열, id가 없는 관계는 null이어야 합니다. 잘못된 성공 응답은 미확정 키를 유지하므로 `status`로 관찰하거나 `retry_pending()` 또는 동일 키로 재시도할 수 있습니다. 이 검증은 새로 생성한 Python opt-in helper와 같은 빌드의 SDK wheel을 함께 사용해야 적용되며, 이전 생성 helper 및 동적 `Client.create`의 기존 동작이나 서버의 값·권한·DB 기본값 검증을 바꾸지 않습니다. 영향을 받지 않는 create는 기존 binding으로 호출합니다. 이 create helper는 compose용이 아닙니다. 기존 binding, 지문 및 SDK wire API는 변경되지 않습니다. `--write-requests`는 `--aggregate-requests`, `--read-only`와 동시에 쓸 수 없습니다.

### 일반 upsert: 선언된 생성·갱신 응답 ID 확인

같은 `--write-requests` 명령은 natural-key `expose upsert`가 선언된 리소스에 대해 `upsert_<resource>`도 생성합니다. 예를 들어 `InventoryBin`의 `keeper, code`가 자연키이고 기존 충돌 전이의 입력이 `delta`라면 다음과 같이 호출합니다. 별도 서버 API나 생성 타입을 추가하는 대신 기존 binding의 요청·응답 타입을 그대로 사용합니다.

```python
from aip_sdk import connect
import binding
from writes import upsert_inventory_bin

client = connect("https://api.example.com", access_token, binding.CONTRACT_FINGERPRINT)
keeper = binding.KeeperId("1")
receipt = upsert_inventory_bin(client,
    {"keeper": keeper, "code": "stock", "quantity": 4},
    {"input": {"delta": 2}}, key="stock-upsert")
```

서버가 기존 자연키 쓰기를 실행하면 생성(`created`) 또는 갱신(`updated`) 응답을 받습니다. 이 선택적 Python helper는 응답의 선언된 Id wire 또는 Uuid 타입을 확인한 뒤에만 같은 키를 확정합니다. 잘못된 응답은 `WriteUnsettled`로 남으며, `client.status()`는 해당 키를 관찰하고 `client.retry_pending()` 또는 동일 키 재호출은 올바른 응답으로 복구합니다. 같은 빌드의 SDK wheel과 새로 생성한 helper를 함께 사용하십시오. 기본 generated upsert와 동적 `Client.upsert`의 기존 동작, create 전용 로컬 catalog, 서버 권한 및 충돌 규칙은 바꾸지 않습니다.

위 예시의 `update`는 충돌 여부가 결정되기 전, **첫 생성에서도** 필요합니다. 전이가 `input` 또는 `expect`를 선언하면 모든 선언 키를 보내고, `patch`가 있으면 `update["values"]`에 하나 이상의 선언 필드를 넣습니다. 셋 모두 없는 전이만 `update` 전체를 생략할 수 있습니다. 현재 기존 및 선택적 생성 Python 시그니처는 생략을 정적으로 허용하므로 서버 계약을 판단할 때 참조할 수 없습니다. 해당 helper는 기존과 동일한 요청을 보내며 정적 입력 검증을 강화하는 helper가 아닙니다.

전체 설명은 저장소의 `product/SDK.md`를 보십시오.

## 실험적 읽기 SSE helper

기존 서버의 `POST /events/subscribe`를 사용합니다. 명시적으로 고정한 계약 지문,
기본 HTTP transport와 호출자가 정의한 row validator가 필요합니다.
아래는 decimal-string ID와 `Event.checked`가 선언된 앱의 예입니다.

```python
def valid_rows(query, rows):
    return all(set(row) == {"id", "checked"}
               and type(row["id"]) is str
               and type(row["checked"]) is bool
               for row in rows)

stream = client.subscribe_read({"read": "Event", "select": ["id", "checked"]},
                               validate_rows=valid_rows)
try:
    for update in stream:
        render(update["rows"])  # snapshot/changed 모두 전체 결과로 교체
finally:
    stream.close()
```

validator는 정확히 `True`를 반환해야 하며, Python 생성 binding의 runtime row descriptor가
아니므로 앱의 선택 필드, 타입 및 nullable 여부를 실제로 검사하는 validator를 제공해야 합니다.
`cancelled` 콜백을 선택적으로 넘기면 동기 I/O 전후의 반복 경계에서 종료합니다.
진행 중인 socket I/O는 client timeout을 따르며 다른 스레드에서 즉시 중단하는 API가 아닙니다.
세션 변경 후 이전 iterator는 결과를 전달하지 않습니다. 재연결은 호출자가 새 iterator를
열어 새 snapshot을 받는 방식이며 자동 retry나 cursor resume은 없습니다.
line 64 KiB/event 256 KiB 상한, 정상 빈 줄로 끝난 frame만 전달, 권한/계약 오류를 예외로 반환합니다.
기존 `events.watch`는 REST polling이며 이 helper와 별개입니다.
loopback wire와 SDK 회귀 검증에 더해 고정된 기존 서버 후보에서 실제 PostgreSQL17.12·서명 bearer
구독, 권한 폐기, 만료 및 배포 변경을 검증했습니다. 최신 전체 서버 재빌드와
정식 지원 판정은 별도입니다. Query WebSocket helper는 제공하지 않습니다.

## 실험적 읽기 WebSocket helper (명시적 외부 adapter)

기본 SDK는 계속 표준 라이브러리만 사용합니다. WebSocket 전송은 SDK가 선택하거나 설치하지 않습니다.
호출자가 제공하는 동기 `ReadWebSocketFactory`를 명시적으로 넘겨 기존 query WebSocket 프로토콜을
사용할 수 있습니다. 아래의 `your_socket_factory`는 호출자가 작성한 adapter입니다.

```python
stream = client.subscribe_read_websocket(
    {"read": "Event", "select": ["id", "checked"]},
    origin="https://your-app.example", socket_factory=your_socket_factory,
    validate_rows=valid_rows,
)
try:
    for update in stream:
        render(update["rows"])
finally:
    stream.close()
```

Factory 인자는 `(url, origin, connect_timeout_seconds, max_message_bytes)`이며, bearer를
받지 않습니다. 연결은 요청된 URL/Origin을 그대로 유지하고 리디렉션을 거부하며 TLS를 검증해야 합니다.
입력 메시지 상한(256 KiB)은 할당 전에 적용해야 합니다. 반환 adapter는 `url`,
`send(text, *, timeout)`, `receive(*, timeout)`, `close()`를 제공해야 합니다.
`receive`는 완전한 text message, 정상 종료에만 None, 시간 초과에는 TimeoutError,
연결 실패에는 OSError를 반환/발생시키며 send/receive/close가 문서화된 유한 시간 안에 끝나야 합니다.
SDK는 URL을 다시 검사한 뒤 기존 첫 auth frame으로만 bearer를 보내며, 원본 socket이나
임의 메시지 송신을 노출하지 않습니다. 연결에 필요한 네이티브 WebSocket 구현과 그 전송 보장은
명시적으로 선택한 adapter 제공자의 책임입니다.

계약 지문 고정, 기본 HTTP 세션 preflight, 명시적 row validator, snapshot/changed 전체 결과,
세션 세대·권한·만료·배포 fence, 취소 및 새 연결의 fresh snapshot 규칙은 읽기 SSE helper와 같습니다.
자동 retry나 이벤트 cursor resume이 없으며 동기 I/O 전후에 취소를 확인합니다.
기존 설치된 테스트 adapter를 사용해 고정 서버 PostgreSQL17.12의 서명 bearer 구독을 실제 검증했습니다.
기본 패키지의 새로운 WebSocket 의존성, provider 통합, 최신 전체 서버 재빌드 및 정식 지원 판정은 별도입니다.

## 호환

`aip_sdk.PROTOCOL`이 이 SDK가 말하는 protocol입니다. 엔진, SDK, protocol 버전의 대응은 저장소의 `COMPATIBILITY.md`가 정본입니다.

## 라이선스

MIT

## 실험적 계약 공존 읽기 클라이언트 (서버 미연결)

별도 `connect_compatibility_reads`는 운영자가 승인한 두 계약의 공통 sync/none operation만 호출합니다. 기존 `connect`의 계약 검증 및 미확정 쓰기 처리는 변경되지 않습니다. 서버 라우팅이 아직 연결되지 않았으므로 현재 서버에서는 실패하며 자동 fallback을 하지 않습니다.

```python
from aip_sdk import connect_compatibility_reads
# Exact local operation descriptors are from `aip service catalog <local-definition>`.
reads = connect_compatibility_reads(base, access_token, local_contract_fingerprint, local_id_wire,
    local_operation_descriptors, server_fingerprint=operator_peer_fingerprint,
    server_facts_digest=operator_peer_facts_digest, allowed_operations=["existing"])
reads.operation("existing", {"text": "abc"})
```

쓰기, job, pending key, token 교체 API가 없습니다. 실제 서버는 현재 권한과 배포 fence를 반드시 검증해야 합니다.


### 실험적 event WebSocket 재연결 (명시적 opt-in)

`client.events.consume_websocket`은 기존 event stream의 canonical decimal cursor 전용이다.
REST `events.watch`의 polling 기본값, query `subscribe_read_websocket`의 fresh snapshot
동작은 변경되지 않는다. query digest로 resume할 수 없다.

```python
from aip_sdk import EventReconnectPolicy, EventResumeError

try:
    checkpoint = client.events.consume_websocket(
        "notifications", persisted_cursor, origin=origin,
        socket_factory=caller_supplied_factory,
        on_event=lambda event: persist_idempotently(event["cursor"], event["payload"]),
        reconnect=EventReconnectPolicy(max_reconnects=3, initial_delay_ms=200, max_delay_ms=1000),
        cancelled=is_cancelled,
    )
except EventResumeError as error:
    # error.code, error.last_cursor; no automatic resync
    handle_terminal_refusal(error.code, error.last_cursor)
```

기존 명시적 `ReadWebSocketFactory`를 재사용하며 기본 SDK는 stdlib-only다.
adapter는 기존 URL/Origin/TLS/redirect 거부·할당 전 256KiB 메시지 상한·유한 I/O timeout 계약
외에도 종료를 분류해야 한다. 정상/going-away 종료만 None, 실제 재시도 가능한 전송 장애만
OSError, 권한·프로토콜·기타 미분류 종료는 typed `AipError`로 전달한다.
callback은 동기적으로 완료해야 한다. callback 예외 또는 awaitable 반환은 불확정 효과로
간주하여 재연결하지 않는다. 전체 최대 1~5회, 50~5000ms 지수 backoff만 허용하며
매 재연결 시 기존 credential/session generation·actor와 원래 token lifetime을 확인한다.
취소는 동기 I/O/대기 경계에서 검사하고 마지막 소비 cursor를 반환한다.
`WIRE.CURSOR_EXPIRED`·권한·세션 만료/교체·계약/배포·프로토콜 오류는 terminal이며
0/latest fallback은 없다. 앱이 독립적으로 상태를 재조회하고 일관성 있는 새 checkpoint를
확인한 뒤 새 구독을 시작해야 한다. 멱등 소비는 앱의 책임이다; exactly-once 또는 원격
부작용 취소를 보장하지 않는다. 실제 preinstalled 테스트 전용 WebSocket adapter의 TCP
합성 peer 및 stdlib mock 증거이며 worker-enabled AIP 서비스 통합 검증은 별도다.
