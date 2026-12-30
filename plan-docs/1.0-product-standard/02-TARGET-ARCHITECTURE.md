# 02 — 목표 아키텍처 및 내부 정제

상태: [TARGET]/[PROPOSAL]. 아래는 논리적 책임 경계이며 모든 상자를 새 crate로 만들거나 기존 엔진을 전면 재작성하라는 뜻이 아니다.

## 1. 기준선

기존 RC 7262182b에서 20개 필수 워크플로와 PG 장시간 시험이 통과했다. canonical fingerprint 병행, 어댑터·facts 중복 통합, preflight, bounded drain, 관리형 worker, effect journal 등은 재사용할 자산이다. 현재 aip-service가 v1 fixture, v2 read, v3 write, v4 worker, v5 SDK, v6 transport, v11 dev-checks를 직접 의존하며 PoC 컴파일러도 CLI에 남아 있다. 실제 분리 여부는 최신 main을 다시 조사한다. [기존 구조 감사](../final-1.0/evidence/FINAL-03-architecture.md) 및 [최종 보고](../final-1.0/FINAL-REPORT.md).

## 2. 목표 책임 구조

~~~text
CLI / DSL / JS·Python 작성 표면 / SDK / HTTP adapters
  -> 정의 해석 · 정적 검사 · 진단
  -> 정본 의미 계약 · 타입 · 정책 · 실행 계획
  -> 공통 실행 관문 (principal, authz, budget, error, lifecycle)
  -> 기능 엔진 (read/write, operation, job/workflow, event, file ...)
  -> infrastructure/provider adapters (PG, Redis, SMTP, IdP ...)
~~~

의존성 방향을 실제 호출 및 Cargo/SDK closure로 검증한다. 상위 어댑터는 기존 엔진에 위임한다. 내부 정본은 transport·SDK 표현에 종속되지 않아야 한다. 각 기능은 필요한 capability만 받으며 전체 내부 상태에 접근하지 않는다. Rust 핵심 엔진과 JS/TS·Python 확장이라는 원칙을 유지한다.

| 책임 | 반드시 공유해야 할 것 | 피할 것 |
| --- | --- | --- |
| 정의·타입 | 동일한 의미와 검증, 기본값 해석, 오류 정본 | 형식별 독립 정책 |
| AuthN | 자격증명에서 검증된 principal·세션 상태 생성 | transport마다 사용자 해석 |
| AuthZ | row/field/operation/tenant 정책, 정책 재평가 | 인증 방식별 다른 업무 권한 |
| Transport | typed mapping, 오류·응답 표현 | 별도 업무 로직, 공통 관문 우회 |
| 실행 | transaction, budget, idempotency, cancellation, diagnostics | 동작별 제각각의 실패 의미 |
| Durable | 상태·lease·retry·effect·recovery | 외부 효과의 원자성 과장 |
| Adapter | 공통 의미/지원 범위와 실제 구현 | silent fallback, raw client 무제한 노출 |
| SDK | 정본 타입·오류·계약 생성 | SDK 자체의 업무 의미 재정의 |

## 3. 기본값과 부분 변경의 공통 모델

[TARGET] 권장 기본값 → 앱 공통 정책 → 리소스/기능 정책 → 명시한 예외 → 검증된 최종 계약. 모든 기능에 모든 단계가 필요한 것은 아니다.

- 설정 스키마에 필드별 기본값, 생략/명시/null 의미, 상속/교체/병합 규칙, 제한 범위 및 출처를 둔다. 모르는 키는 조용히 무시하지 않는다.
- 운영 비밀·환경 구성은 공개 계약과 분리하고 진단에는 필요한 최소 정보만 제공한다.
- 인증·인가·자원 상한처럼 완화할 수 없는 조건은 우선순위로 덮어쓰지 않는다. 허용 변경과 금지 변경을 정적/부팅/런타임에 검증한다.
- 기본값의 최종 해석을 CLI 또는 machine-readable catalog에서 확인할 수 있게 한다. 같은 의미를 여러 방식으로 표현해 불필요한 의미 차이가 생기지 않게 한다.
- 공통 정책 참조는 하나의 권장 방식으로 수렴한다. 여러 설정 시스템이나 범용 매크로 언어를 만드는 것을 목표로 삼지 않는다.
- 기본값 변경은 버전·호환성 영향이 있는 공개 결정으로 취급한다.

## 4. 선언 조합과 관리형 확장

기존 transition/bundle/compose/workflow 등 실제 실행 primitive를 먼저 조사한다. 조건·bounded 반복·선행 결과 참조·보상·오류 처리의 공통 의미를 설계하되 불필요하게 일반 목적 언어를 재발명하지 않는다. 정적 타입·권한·비용 계획과 runtime budget을 함께 적용한다.

특수 동작은 공식 JS/TS·Python 확장으로 수용한다. 업무 코드만 작성하고 인증된 주체, 허용 capability, 타입 검사, 실행 취소, 로그, 트랜잭션, 외부 효과 수명을 엔진이 담당한다. Worker pool은 호출 간 데이터 격리와 취소·자원 회수의 동등성이 증명된 경우에만 도입한다. ABI 변경과 지속 job 업그레이드는 명시적으로 검토한다.

## 5. 외부 인프라 및 HTTP

논리 capability와 provider별 연결을 분리한다. provider는 지원 계약, 필수 구성, 비밀 참조, 오류 분류, 타임아웃, 제한 및 상태 확인을 제공한다. 기존 공급자의 구체적 의미가 다른 경우 공통화할 수 있는 부분과 다른 부분을 명시한다.

AIP 고유 wire는 기본이다. REST, multipart, webhook, OpenAPI는 가능한 한 기존 동작에 연결하는 ingress/egress 표현이다. 모든 경로가 동일한 실행 관문을 통과해야 한다. 공개 route가 내부 전용 동작을 우연히 노출하지 않도록 등록 시 검증한다. 사용자 임의 코드와 실행 권한의 경계를 보존한다.

## 6. Spike와 개인 프로젝트 정제

- 현재 전체 tree와 내용, Cargo feature graph, SDK import closure, 빌드·패키징·CI·문서 의존을 조사한다. 실제 제품 의존인 spike는 품질·책임·경계를 검토하고 적합한 정식 모듈로 승격한다. 단순 rename 금지.
- 기존 crates와 역할이 겹치는 경우 통합·분리·유지의 대안을 비교한다. PoC와 정식 제품이 같은 CLI에서 혼동되는 문제를 해소한다. 공개 명령 제거는 호환 결정 대상이다.
- 개인 프로젝트 및 특정 앱 포팅 산출물은 현재 제품 tree에서 제거한다. 기술 조건은 독립적으로 설계한 범용 fixture 및 conformance test로 재검증한다. 기존 코드를 이름만 바꿔 복사하지 않는다.
- 민감정보·라이선스 우려는 내용 복제 없이 보고한다. Git 이력은 이번 작업에서 수정하지 않는다. 신규 저장소 생성·이관은 창시자의 후속 지시 사항이다.
- 제거 전후 테스트 의미와 실행 범위를 매핑한다. 제품에 필요한 참조가 끊어지거나 보안 시험이 감소하면 완료하지 않는다.

## 7. 안전한 전환 순서

현행 고정 SHA 기준선 → 의존성 지도 및 테스트 의미 목록 → 최소 책임 분리와 기존 계약 유지 → 영역별 수직 구현 → 외부 인터페이스 및 SDK 정합 → 독립 검증 → 새 고정 SHA RC. 임의 전면 재작성, 공유 파일 동시 수정, 검증 약화 금지. 각 구조 결정은 장단점·기존 코드·변경 영향·증거를 기록한다.
