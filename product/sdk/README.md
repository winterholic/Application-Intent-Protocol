# AIP TypeScript SDK

TypeScript caller SDK for [Application Intent Protocol](https://github.com/winterholic/Application-Intent-Protocol) services.

Application Intent Protocol(AIP) 서비스를 호출하는 TypeScript SDK입니다. 서버가 최종 권한을 가지며, 이 SDK는 배포된 계약이 노출한 읽기, 전이, 묶음 쓰기, operation, job만 표현합니다.

## 설치

패키지 이름과 설치 경로는 릴리스 노트의 설치 안내(`product/INSTALL.md`)를 따릅니다. 1.0.0 공개 전에는 이름이 잠정입니다.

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
