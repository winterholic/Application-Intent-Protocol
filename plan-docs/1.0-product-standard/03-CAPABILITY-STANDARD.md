# 03 — 백엔드 기능별 목표 수준

기준선은 기존 [SUPPORT](../../product/SUPPORT.md), [LIMITS](../../product/LIMITS.md), [FEATURE-CATALOG](../../product/FEATURE-CATALOG.md), [FINAL-17](../final-1.0/matrix/feature-matrix.md), [FINAL-REPORT](../final-1.0/FINAL-REPORT.md)이다. 아래 목표는 아직 지원한다는 주장이 아니다. 현행 기능과 구현 중 변경은 최신 코드·실제 시험으로 확인한다.

P0는 1.0 출시 필수 목표, P1은 출시 전 최대 확보 및 미달 시 명시적 검토, P2는 1.1 이후 검토 가능 영역이다. P0의 상세 설계와 P1의 경계는 검증 및 창시자 결정을 통해 확정한다.

## 1. 인증·인가·사용자 관리 (AUTH/SEC)

현재 공식 경로는 RS256 JWT 및 외부 IdP 중심이고 별도 계정·OAuth·privacy 구현이 일부 존재한다. API Key 수명 관리 및 공통 세션 방식은 지원 근거가 부족하다. 이를 인증 수단과 업무 principal/인가를 분리해 개선한다.

| 일반 요구 | 목표 UX | 변형·예외 | 우선 |
| --- | --- | --- | --- |
| 사용자 인증 | 안전한 권장 방식 선택·설정 | session/JWT, 만료·폐기·회전 | P0 |
| 계정 수명 | 가입·로그인·로그아웃·검증·복구 흐름 재사용 | 외부 IdP, 사용자 스키마 연계 | P0 |
| 기계 인증 | API key 발급·범위·만료·폐기 또는 명시적 IdP 연결 | 서비스 주체 정책 | P0 |
| 업무 인가 | 공통 actor·role·attribute 정책 | 리소스/operation별 제한 | P0 |
| 조직·tenant | 격리 및 멤버십 정책 opt-in | 관리자 위임·권한 변경 | P0 |
| 보안 운영 | 감사·rate limit·secret·민감정보 정책 | 공급자별 키 관리·암호화 | P0/P1 |

목표 사용 예: 세션을 선택하고 만료만 바꾸면 기존 보안 속성과 업무 인가는 유지되어야 한다. 외부 IdP가 업무적으로 적합하면 연동을 허용한다. 세션·토큰·API key의 지원은 각각 실제 수명과 실패 경계를 확인한다. 암호 구현을 새로 발명하지 않는다. 사용자 동의, 데이터 삭제·export, 비밀정보 redaction을 경계에 포함한다.

## 2. HTTP·통신 (HTTP)

현재 AIP 고유 wire 및 비동기 202 webhook이 있고 맞춤 REST/응답/일반 multipart/OpenAPI는 게이트웨이에 의존했다. 고유 wire를 보존하면서 기존 실행 계약을 외부 HTTP 형태에 매핑한다.

| 일반 요구 | 목표 UX | 검증 핵심 | 우선 |
| --- | --- | --- | --- |
| 맞춤 route | path/method를 기존 동작에 연결 | 고유 wire와 같은 업무·권한 결과 | P0 |
| 입력·출력 | path/query/body의 typed mapping, status/header | 명시적 거부·계약 생성 | P0 |
| webhook | 비동기/제한된 동기 응답 및 서명·중복 정책 | 정상/중복/지연·실패 | P0 |
| 공통 요청 정책 | CORS, rate limit, validation, tracing, 제한된 hook | 중복 middleware 없이 정책 적용 | P0 |
| 파일 요청 | multipart/binary 및 크기 제한 | 안전한 streaming/오류 | P0 |
| OpenAPI | REST 선언에서 생성 | 실제 입력·출력 계약과 일치 | P0 |
| 특수 protocol | adapter 확장 | 필요성·공수 증거에 따라 | P2 |

예시(가상): route POST "/orders" { invoke Order.create; success 201 }. 별도 Order 서비스나 Controller를 생성하는 의미가 아니다. 보안 통제 없는 임의 middleware는 목표가 아니며, 같은 정책을 여러 경로에 적용하는 것이 목표다.

## 3. 데이터·영속성 (DATA)

현재 CRUD, 관계, 정책, aggregate, report/window, upsert, bundle의 실검증 자산이 있다. 저장 Float/Int64, typed array/object, 일부 nullable/관계/집계·업무 timezone, 부분 성공 등의 제약은 재평가한다.

| 영역 | 목표 | 우선 |
| --- | --- | --- |
| 타입 | Int/Int64/Float/Decimal/Time/Url 등 의미·범위·wire 통일; 저장 배열/구조화 객체 검토 | P0 |
| 읽기 | 복합 관계·필터·정렬·페이지·검색·집계·계산의 조합 | P0 |
| 시간 | 업무 timezone·기간·만료·날짜 계산 | P1 |
| 쓰기 | 내부 전용 create, atomic compose, upsert, typed 결과 | P0 |
| 참조 | 참조 가능성과 읽기 가시성의 별도 정책 검토 | P0 |
| bulk | 원자/부분 성공을 명확히 선택, 처리 한도 | P1 |
| 복잡 질의 | 안전한 정형 조합·관리형 확장, SQL 전면 복제 금지 | P1 |
| DB 확장 | PG 우선, MySQL·기존 DB·새 adapter의 의미 계약 | P1/P2 |

타입이 저장·정의·HTTP·SDK·worker·migration 사이에서 다르지 않아야 한다. 정책에 의해 숨긴 데이터가 집계·정렬·참조 등에서 우회 노출되지 않도록 검증한다. 일반 기능을 확장으로 대체하는 경우 구현 공수와 이유를 기록한다.

## 4. 비즈니스·워크플로·Job (BIZ/FLOW/JOB)

현재 transition, bundle, compose, durable job, workflow graph, wait/signal, effect journal이 존재한다. 일반 조건·반복, 승인·반려, Saga 보상은 앱별 코드로 많이 종결되었다. 재사용 가능한 상위 표현으로 흡수한다.

| 요구 | 목표 | 우선 |
| --- | --- | --- |
| 업무 규칙 | 공통 predicate/validation/업무 오류의 재사용 | P0 |
| 조건·분기 | 제한된 typed 조건 및 결과 참조로 동작 조합 | P0 |
| 반복 | bounded list 처리, 비용·실패·동시성 명시 | P0 |
| 승인 | 승인·반려·quorum·기한·담당 변경의 재사용 | P1 |
| 보상 | 상태 전이·실패 처리·보상 동작과 중복 방지 | P0 |
| Job | 수명·lease·queue·priority·cancel·retry/DLQ | P0 |
| 시간 | 예약·cron·timezone·misfire·복구 | P1 |
| 외부 효과 | 멱등·미확정 상태·대사 정책, 외부 보장 한계 명시 | P0 |

사례: 주문 후 재고 예약, 결제 성공이면 확정과 알림, 실패면 재고 복구. DB transaction과 외부 효과를 분리하고 지속 실행 상태·보상·실패 계약을 공통 처리한다. 업무 조건만 앱이 작성한다. 안전한 transaction 경계를 깨는 자유도를 제공하는 것이 목표는 아니다.

## 5. 외부 연동·파일·실시간·캐시 (INT/FILE/RT/CACHE)

현재 provider modules·managed HTTP·object/file·event/stream·SDK cache 등이 있다. 서버 조회 캐시는 기존 결정으로 제외됐으며, 실시간 채널 ACL은 앱 조합, 일부 provider는 mock 근거에 그쳤다. 기존 판단을 원칙과 실제 요구에 비추어 재검토한다.

| 기능 | 기본·선택·부분 변경 목표 | 우선 |
| --- | --- | --- |
| outbound HTTP | named integration, 인증·typed 응답·timeout·retry·budget | P0 |
| provider | 공통 capability, 구현 교체 시 업무 계약 유지 | P0 |
| 알림 | 템플릿, SMTP 등 검증된 provider, 실패·수신 상태 | P1 |
| 결제 | checkout/callback/refund/reconcile의 공통 계약 | P1 |
| 파일·객체 | 저장소 선택, 크기·타입·권한·lifecycle | P0 |
| 이벤트 | 발행·구독·전달/순서·복구 의미 명시 | P1 |
| SSE/WS | 채널·인가·재연결·backpressure·종료 | P1 |
| cache | opt-in scope/TTL/무효화/provider 및 정책 변화 대응 | P1 |
| AI 연동 | typed model/stream·usage budget·취소 | P1 |

실제 provider가 없으면 mock과 구분한다. 안전한 기본 캐시를 증명하기 전에는 활성화하지 않는다. 외부 인프라를 자체 구현할 필요는 없으며 adapter를 통한 반복 코드 감소가 성공 기준이다.

## 6. 문법·SDK·확장·AI 개발 경험 (LANG/DEFAULT/EXT/SDK/AI/DX)

정의 작성 표면은 하나의 의미·타입·정책 정본을 공유한다. 기본값 해석·부분 변경·재사용·조합이 일관되어야 한다. 생성 SDK에 Time/Url이 never로 나타나는 알려진 불일치를 해결한다. Python/TS 설치와 부정 typecheck를 포함한다. 공식 확장 ABI, 패키지 의존, 로그, 취소·격리, worker 비용을 검토한다.

AI는 기계 판독형 기능·기본값·진단·의미 diff·실행 계획으로 필요한 기능을 발견한다. 특수 구현을 발명하거나 긴 지침에 의존하지 않고 공개 문서로 구현해야 한다. 테스트·시드·시간 제어는 개발 전용의 분리된 실행 환경에서 지원한다. 운영 환경에서 개발 전용 동작이 열리지 않아야 한다.

## 7. 운영·배포 (OPS/RC)

현재 PG17, Linux/macOS 지정 플랫폼, 수동 RC와 long soak 기반을 유지한다. Migration 범위 축소의 기존 데이터 검사, 구·신 client 계약 공존, 지속 job의 업그레이드, 롤백·백업 복원, 관측 및 외부 환경 재현성을 개선한다. 첫 release 산출물·attestation·설치·소스 빌드·glibc 등 실제 배포 검증을 수행한다. 범용 DB 전체 지원, Windows, 특수 protocol 및 초대규모 분산은 P2 가능하나 아키텍처 경계를 확보한다.

각 영역의 세부 수용 조건은 [체크리스트](04-IMPLEMENTATION-CHECKLIST.md)를 따른다. 목표 미달을 기존 DONE으로 숨기거나 공식 지원 문서를 근거 없이 확대하지 않는다.
