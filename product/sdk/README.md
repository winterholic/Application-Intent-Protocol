# AIP TypeScript SDK

TypeScript caller SDK for [Application Intent Protocol](https://github.com/winterholic/Application-Intent-Protocol) services.

Application Intent Protocol(AIP) 서비스를 호출하는 TypeScript SDK입니다. 서버가 최종 권한을 가지며, 이 SDK는 배포된 계약이 노출한 읽기, 전이, 묶음 쓰기, operation, job만 표현합니다.

## 설치

패키지 이름과 설치 경로는 릴리스 노트의 설치 안내(`product/INSTALL.md`)를 따릅니다. 1.0.0 공개 전에는 이름이 잠정입니다. 레지스트리 게시가 확인되기 전에는 제공된 로컬 SDK tarball을 `npm install --offline ./<SDK-tarball>.tgz`로 설치하십시오. 아래 registry 설치 명령은 해당 패키지가 게시된 뒤에만 사용할 수 있습니다.

```sh
npm install @aip/sdk
```

## 사용

SDK는 `aip service gen`이 만든 계약 binding과 함께 씁니다. binding의 계약 지문(`contractFingerprint`)이 배포된 서비스와 다르면 서버가 `WIRE.CONTRACT_MISMATCH`로 거절합니다. 배포가 바뀌면 binding을 다시 생성하십시오.

```ts
import { connect } from "@aip/sdk";
import { contract } from "./binding.js";

const client = connect("https://api.example.com", accessToken, contract);
```

### Json 읽기 정수 범위 검사 (선택 사항)

```ts
const strict = connect("https://api.example.com", accessToken, contract, undefined, {
  rejectUnsafeJsonIntegers: true,
});
```

기본값은 기존과 같은 `false`입니다. 켜면 생성 읽기 descriptor가 선택한 `Json` 필드(직접 읽기 및 연결된 관계의 투영) 내부의 배열과 객체를 검사합니다. JavaScript로 해석된 정수형 숫자가 안전 정수 범위(±9,007,199,254,740,991)를 벗어나면 `CLIENT.PROTOCOL_ERROR`로 캐시 저장이나 구독 행 반환 전에 거부합니다. 문자열, null, 안전한 정수, 일반적인 소수 및 다른 scalar 필드의 기존 판정은 그대로입니다. 이 설정은 개별 client 생성 때 고정됩니다.

이는 무손실 JSON parser가 아닙니다. JSON.parse 이후 검사하므로 이미 반올림되어 안전 정수 또는 다른 소수가 된 원래 소수 표기의 정확도는 보증하지 않습니다. 요청, equality filter 입력, 쓰기, 확장 및 비생성 동적 client는 이 설정으로 검증되지 않습니다. 정확한 큰 정수와 십진수를 왕복해야 하는 애플리케이션은 Json 내부에서 문자열 표현을 계약으로 정하거나, 해당 값에 맞는 개별 선언 scalar를 사용하십시오. 기본 client에서 큰 Json 숫자를 읽어 그대로 equality filter로 재사용하면 원래 저장된 값과 다를 수 있습니다.

### 일반 standalone 집계: 생성된 타입 사용

설치한 SDK를 사용하는 별도 client 프로젝트에서 실제 정의 파일(여기서는 예시 `app.aip`)로 전체 binding과 선택적 집계 helper를 생성합니다. `--sdk-import`에는 설치한 npm 패키지 이름을 쓰고, NodeNext로 컴파일할 TypeScript에서는 생성 binding의 **실행 시 `.js` 경로**를 helper에 지정합니다. 동일 정의와 ID wire를 사용해야 합니다.

```sh
aip service gen app.aip --wire decimal --lang ts --sdk-import @aip/sdk --out binding.ts
aip service gen app.aip --wire decimal --lang ts --aggregate-requests --binding-import ./binding.js --out aggregates.ts
```

정의에 `Measurement.completedCount` standalone Int 집계와 필수 `stationId: Station.Id` 입력이 선언된 경우, 별도의 요청 타입이나 cast 없이 다음처럼 호출합니다.

```ts
import { connect } from "@aip/sdk";
import { contract, type Id } from "./binding.js";
import { aggregateInteger } from "./aggregates.js";

const client = connect("https://api.example.com", accessToken, contract);
const stationId: Id<"Station"> = "1";
const completed = await aggregateInteger(client, {
  aggregate: "Measurement.completedCount", input: { stationId },
}); // number | null
```

`aggregateDecimal`은 선언된 Decimal 집계에만 생성되며 정확한 문자열을 돌려줍니다. 일반 binding의 지문과 기존 SDK 호출은 바뀌지 않습니다. helper는 binding 지문이 다르면 import 시 거절하지만 서버의 실제 권한·값 범위·필터 상한을 대신 검증하지 않습니다. 번들러나 TypeScript 원본 실행기에서 쓰는 상대 import 경로는 해당 실행 환경을 따릅니다. 생성물은 배포 묶음이 아닌 별도 client 작업 디렉터리에 둡니다.

### 일반 create: Time/Url 및 DB 기본값 생략

배포된 정의에 기존 ordinary `expose create`가 있고, 현재 고정 binding이 표현하지 못하는 Time/Url 또는 non-null `default database` 필드가 있다면 별도 client 작업 디렉터리에 선택적 write helper를 생성합니다. 두 생성 명령 모두 실제 설치한 npm 이름과 같은 ID wire를 사용합니다(아래 decimal 예시). NodeNext 컴파일에서는 실제 실행 import 경로 `.js`를 지정합니다.

```sh
aip service gen app.aip --wire decimal --lang ts --sdk-import @aip/sdk --out binding.ts
aip service gen app.aip --wire decimal --lang ts --sdk-import @aip/sdk --write-requests --binding-import ./binding.js --out writes.ts
```

예시 정의에서 `Ticket.title: Text`, `Ticket.priority: Int default database`와 `Draft.title`, `Draft.owner: Editor`, `Draft.occurred: Time`, `Draft.link: Url`이 ordinary create에 노출되었다면 별도 요청 타입이나 cast 없이 다음처럼 씁니다. `accessToken`은 기존 앱의 실제 액세스 토큰입니다.

```ts
import { connect } from "@aip/sdk";
import { contract, type Id } from "./binding.js";
import { createOrdinary } from "./writes.js";

const client = connect("https://api.example.com", accessToken, contract);
const owner: Id<"Editor"> = "1";
const ticket = await createOrdinary(client, { create: "Ticket", values: { title: "Example" } }, { key: "ticket-example" });
const draft = await createOrdinary(client, {
  create: "Draft", values: { title: "Reference", owner, occurred: "2026-12-31T03:00:00Z", link: "https://example.test/reference" },
}, { key: "draft-example" });
```

`priority` 생략은 채택한 DB에 실제로 존재하는 선언된 기본값을 적용할 수 있게 하며, 명시적 null과 다릅니다. Time/Url은 기존 문자열 wire를 사용합니다. 키는 동일 논리 요청의 재전송에 동일하게 유지합니다. helper는 binding 지문을 확인하고 기존 atomic create 호출에 위임할 뿐이며 서버의 값·권한·DB 기본값 검증을 바꾸지 않습니다. 영향을 받지 않는 create는 기존 binding으로 호출하고, compose/upsert용 helper가 아닙니다. 기존 binding, 지문 및 SDK wire API는 변경되지 않습니다. `--write-requests`는 `--aggregate-requests`, `--read-only`와 동시에 쓸 수 없습니다.

전체 설명은 저장소의 `product/SDK.md`를 보십시오.

## 실험적 query WebSocket 읽기 구독

기존 query SSE와 별개로 SDK의 `subscribeReadWebSocket`은 브라우저의 기존 인증
frame과 query 구독을 사용하며 생성 row descriptor를 재사용합니다.

```ts
const controller = new AbortController();
try {
  for await (const update of client.subscribeReadWebSocket(
    { read: "Event", select: ["id", "title"] }, { signal: controller.signal },
  )) {
    render(update.rows); // snapshot/changed 모두 전체 결과로 교체
  }
} finally {
  controller.abort(); // 대기 중인 연결/다음 frame도 종료
}
```

인증/만료·세션 변경·계약·권한 오류는 실패로 전달하며 새 연결은 새 snapshot입니다.
이벤트 cursor resume, 자동 재연결, 임의 송신이나 원본 socket API는 제공하지 않습니다.
대기 중 iterator는 signal로 취소하고, 유휴 iterator는 return()으로 닫을 수 있습니다.
브라우저 WebSocket의 Origin은 운영 서버 설정에 따라 허용되어야 합니다.
고정 기존 서버 PostgreSQL17.12 및 native Node24 WebSocket/Origin loopback,
브라우저형 mock과 portable SDK 시험을 검증했습니다. 실제 브라우저 실행 및
최신 전체 서버 재빌드와 정식 지원 판정은 별도입니다.

## 호환

이 패키지가 말하는 protocol은 `package.json`의 `aip.protocol` 필드에 있습니다. 엔진, SDK, protocol 버전의 대응은 저장소의 `COMPATIBILITY.md`가 정본입니다.

## 라이선스

MIT

## 실험적 계약 공존 읽기 클라이언트 (서버 미연결)

기존 `connect`의 정확한 계약 검증과 미확정 쓰기 복구는 그대로입니다. 별도 `connectCompatibilityReads`는 운영자가 승인한 서로 다른 두 계약의 **공통 sync/none operation 전용** 클라이언트입니다. 실제 호환 서버 라우팅이 구현된 뒤에만 사용할 수 있습니다. 현재 서버에는 이 기능이 연결되지 않았으므로 요청은 실패하며 일반 호출로 자동 전환하지 않습니다.

```ts
import { connectCompatibilityReads } from "@aip/sdk";
const reads = connectCompatibilityReads(base, accessToken, contract, {
  serverFingerprint: operatorPeerFingerprint,
  serverFactsDigest: operatorPeerFactsDigest,
  allowedOperations: ["existing"],
});
// `contract` is the local generated binding. Every call rechecks the explicit catalog.
await reads.operation("existing", { text: "abc" });
```

쓰기, job, pending key, token 교체 API가 없습니다. 서버의 현재 권한과 배포 fence는 항상 별도로 검증되어야 합니다.


## 실험적 event WebSocket 재연결 (명시적 opt-in)

`consumeEventWebSocket`은 **event stream** 전용이다. 기존 단일 연결
`connectEventWebSocket`과 REST `events.watch`의 기본 동작은 바뀌지 않는다.
query snapshot/changed의 digest를 event resume cursor로 사용하면 안 된다.

```ts
import { consumeEventWebSocket } from "@aip/sdk";

const checkpoint = await consumeEventWebSocket({
  url: socketUrl, token, sessionExpiresAtMs,
  subscription: { stream: "notifications", after: persistedCursor, contractFingerprint },
  signal: sessionAbort.signal,
  reconnect: { maxReconnects: 3, initialDelayMs: 200, maxDelayMs: 1000 },
  onEvent: event => persistIdempotently(event.cursor, event.payload),
});
```

호출자는 세션 교체 시 signal을 취소하고 별도 새 구독을 시작해야 한다.
전체 실행에서 최대 1~5회만 재연결하며 50~5000ms 지수 backoff를 적용한다.
성공적으로 소비한 마지막 checkpoint에서만 다시 연결한다. 비동기 소비 중
연결이 끊겨 효과가 불확정이면 재연결하지 않고 `CLIENT.CONSUMER_ERROR`로
종료한다. 예외의 `code`와 `lastCursor`를 확인하라.
`WIRE.CURSOR_EXPIRED`는 자동으로 0/latest로 이동하지 않는다. 앱이 독립적으로
최신 상태를 다시 조회하고 새 checkpoint의 일관성을 명시적으로 확인한 뒤
새 구독을 시작해야 한다. 권한/만료/배포/계약/프로토콜 오류는 재시도하지
않는다. exactly-once 전달이나 원격 부작용 취소를 보장하지 않는다.
실제 TCP loopback 합성 peer 및 mock 증거이며 실제 worker-enabled AIP 서비스
재연결 검증 및 지원 판정은 별도다.
