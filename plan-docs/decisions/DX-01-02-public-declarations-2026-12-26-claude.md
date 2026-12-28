# DX-01 / DX-02: 호출자에게 보이는 선언 카탈로그와 기능 레지스트리 (2026-12-26, claude)

> Repository purification note: historical application-specific references were retired. Retained assertions describe historical design or evidence at the old revision, not current independent acceptance.

상태: 구현됨(PostgreSQL, MySQL 8.4). 승인: 창시자 2026-12-26(권장 설계 구현 승인, 열린 선택은 담당 에이전트가 결정). 증거: `plan-docs/backend-capability/dxgap-gaps-2026-12-27-claude.md`.

## 문제

런타임 `/capabilities`는 operation 설명자와 인프라 항목만 돌려준다. read/apply/create/compose/aggregate/upsert와 2026-12-26에 들어온 기능(operation stream, ctx.http.stream, ctx.model, workflow/wait/signal, priority, window, upsert)은 로컬 `aip service catalog`에만 있었고, 그 출력은 실행 digest, read-only fingerprint, report 원본 정의, 구현 이름까지 담은 작성자 도구라 런타임 응답으로 재사용할 수 없었다(`dx01-dx02-live-public-projection-decision-2026-12-25.md`). 운영자 설정 기능(동의, 위임, 본인 확인, rate limit, provider 모듈, settle, Redis TLS)은 어디에도 목록이 없었다.

## 선택한 설계

1. **공유 projector**: `spikes/spike-v5-sdk/src/public_catalog.rs`의 `public_declarations(facts, wire)`가 `aip-public-declarations/1`을 만든다. CLI와 transport가 같은 함수를 부르므로 두 값은 같은 바이트다. 허용 목록 방식이다. 이름, 타입, 범위, budget, 수명, workflow 모양만 복사하고 작성자 facts에서 지우는 방식이 아니다. 제외: 실행 digest, read-only fingerprint, 정책·기본값 식, `implementation`, `access` 이름(종류만 `accessKinds`), 노출하지 않은 resource, 내부 전이·확장, report·window 계산 정의, compose `sources`·`constants`, 쓰기 확장의 `access`, `nativePlan`.
2. **opt-in wire**: `POST /capabilities`의 본문은 `{}`(기존 응답, 바이트 그대로) 또는 정확히 `{"projection":"aip-public-declarations/1"}`이다. 후자는 `declarations`와 `runtime`을 더한다. 다른 member, 다른 값, 다른 타입은 `WIRE.BAD_REQUEST`다. 알 수 없는 미래 projection을 조용히 받아 모호한 메타데이터를 만들지 않는다. 세션 검증, 어댑터 readiness fence, 만료 확인은 기존 경로를 그대로 지나며 PostgreSQL과 MySQL이 같은 `capability_catalog`를 쓴다.
3. **대상(audience)**: 검증된 세션이 있는 모든 principal. 이 projection은 호출자가 올바른 요청을 만드는 데 필요한 선언이며 값이나 데이터를 담지 않는다. 호출자별 권한 판정은 하지 않는다(`authorization: "checked-on-call"`). 호출자 한정 발견(grant 어휘)은 만들지 않았다.
4. **기능 레지스트리** `aip-feature-catalog/1`: 정적 목록(id, area, source, adapters, title, docs). `source`는 `definition`(정의 선언), `access`(operation access), `operator`(운영자 설정·명령). 정의가 쓰는 기능은 facts에서 계산해 `featuresInUse`로 보고하고, 서버가 관측할 수 있는 운영자 설정은 `runtime.configured`에만 싣는다. 관측할 수 없는 설정은 목록에 없다(없다는 말이 꺼짐은 아니다). 지원하지 않는 adapter(예: stream, privacy는 PostgreSQL 전용, Mongo·Redis worker capability와 Redis TLS는 MySQL service 경로)는 레지스트리에 사실대로 적는다.
5. **스키마와 SDK**: `spec/public-declarations.schema.json`, `spec/feature-catalog.schema.json`. TypeScript `fetchDeclarations`/`validateDeclarations`, Python `Client.declarations()`/`validate_declarations`가 같은 검증을 한다. 검증에 실패하면 값을 통째로 거절한다. 생성 binding과 fingerprint는 바뀌지 않는다.
6. **문서**: `product/FEATURE-CATALOG.md`는 레지스트리에서 생성하고, 오래되면 `tools/feature_catalog_doc.py`가 실패한다(stale 탐지).

## 대안(기각)

- 기존 `definition_catalog`를 런타임에 그대로 반환: digest, 정책 파생값, 구현 이름이 샌다.
- 기본 `/capabilities`에 새 member를 항상 추가: 기존 SDK와 고정 지문, 응답 크기 계약을 바꾼다.
- 헤더로 협상: wire 필드로 충분하고 프록시가 헤더를 지울 수 있다.
- 호출자별로 정책을 평가해 보이는 것만 반환: 정책 평가는 호출 시점의 일이고 발견이 권한 오라클이 된다.
- 레지스트리를 정의 언어에 선언: 운영자 기능은 정의에 없다.

## 호환성

기본 응답, operation 설명자, fingerprint, 생성 binding, 실행 digest는 변하지 않는다(기존 테스트와 `capabilities_declarations`가 default 응답에 `declarations`/`runtime`이 없음을 고정). `aip service catalog`에는 `publicDeclarations`, `featureCatalog` member가 더해졌고 `--public` 플래그가 추가됐다(작성자 도구, 추가만).

## 보안

허용 목록 구성이라 새 facts 키가 자동으로 새지 않는다. 음성 오라클: private 메타데이터(access 이름, implementation, 행 정책, 필드 정책)만 바꾼 정의는 같은 projection과 fingerprint를 낸다(Rust, HTTP, 실제 서비스 CLI 테스트). 익명과 만료 세션은 거절한다. 응답 크기는 정의 크기에 비례하고 기존 1 MiB 전송 한도 안이다. 가장 큰 저장소 정의(historical application evidence (retired; not current proof))의 projection은 27,015바이트(작성자용 전체 카탈로그는 46,775바이트)다. 한도를 넘는 정의는 만들어 보지 않았다.
