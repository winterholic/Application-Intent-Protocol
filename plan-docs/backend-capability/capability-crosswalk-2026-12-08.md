# Historical capability → current execution backlog crosswalk

The historical 105 capabilities and the current 126 backlog tasks are different denominators. These links indicate related work, not proof of product support, nor an exclusive one-to-one mapping. Some tasks address new or cross-cutting concerns and do not need a legacy ID. Support decisions stay in product/SUPPORT.md. Runtime evidence is exact-SHA and adapter-specific.

| Legacy ID | Capability | Related checklist IDs |
|---|---|---|
| A01 | CRUD | DATA-20, EXEC-04, APP-01 |
| A02 | 관계 데이터 조회 | DATA-08, DATA-09, DATA-10 |
| A03 | 복잡한 조건과 집계 | DATA-01, DATA-02, DATA-03, DATA-04, DATA-05, DATA-06, DATA-07, DATA-14, DATA-15 |
| A04 | 검색과 필터링 | DATA-12, DATA-13 |
| A05 | 정렬과 페이지네이션 | DATA-09, DATA-11 |
| A06 | Bulk Operation | DATA-20, DATA-21 |
| A07 | 데이터 검증 및 변환 | DATA-16, DATA-17, DATA-18, DATA-19, DATA-23 |
| A08 | 트랜잭션 | EXEC-07, SEC-05 |
| A09 | 낙관적·비관적 잠금 | SEC-05, EXEC-07 |
| A10 | 캐시 | DATA-22 |
| A11 | Migration | OPS-03, OPS-04, OPS-05 |
| A12 | 데이터베이스별 기능 차이 | RT-12, RT-13, RT-14 |
| B01 | 인증과 인가 | SEC-06, SEC-08, SEC-13 |
| B02 | RBAC / ABAC | SEC-03 |
| B03 | 사용자·조직·테넌트 격리 | SEC-02, APP-04 |
| B04 | 리소스별 접근 정책 | SEC-01, SEC-04, SEC-05 |
| B05 | 세션 및 토큰 | SEC-08, SEC-13, OPS-06 |
| B06 | API Key | SEC-06 |
| B07 | 위임 접근 | SEC-04, SEC-07 |
| B08 | Rate Limiting | SEC-12 |
| B09 | Audit Logging | SEC-11, OPS-07 |
| B10 | 민감 정보 보호 | SEC-09, SEC-14 |
| B11 | 비밀 정보 관리 | SEC-10 |
| C01 | 조건문과 분기 | EXEC-05 |
| C02 | 반복 처리 | EXEC-05 |
| C03 | 데이터 변환 | EXEC-02, DATA-23 |
| C04 | 다단계 업무 처리 | EXEC-04, JOB-02, JOB-04 |
| C05 | 상태 머신 | JOB-04, APP-03, APP-04 |
| C06 | 업무 규칙 | EXEC-06 |
| C07 | 유효성 검사 | DATA-23, DX-05 |
| C08 | 승인 및 반려 | JOB-05, APP-04 |
| C09 | 재시도 | JOB-08, HTTP-11 |
| C10 | 보상 작업 | JOB-06, JOB-07 |
| C11 | 멱등성 | JOB-01, JOB-07 |
| C12 | 복합 트랜잭션 | EXEC-04, EXEC-07 |
| C13 | 예외 처리 | EXEC-08 |
| D01 | Job Queue | JOB-01, JOB-08 |
| D02 | Scheduler | JOB-09 |
| D03 | Cron | JOB-09 |
| D04 | 지연 실행 | JOB-09 |
| D05 | 장기 실행 작업 | JOB-04, EXEC-11 |
| D06 | 작업 상태 조회 | JOB-04, OPS-07 |
| D07 | 작업 취소 | JOB-04, EXEC-11 |
| D08 | Retry / Backoff | JOB-08 |
| D09 | Dead Letter Queue | JOB-08 |
| D10 | 작업 간 의존성 | JOB-02 |
| D11 | 병렬 실행 | JOB-03 |
| D12 | 분산 작업 | JOB-12 |
| E01 | Domain Event | JOB-10 |
| E02 | Event Handler | JOB-10 |
| E03 | Pub/Sub | JOB-10, RT-03 |
| E04 | Kafka·RabbitMQ 등 메시지 브로커 | JOB-11 |
| E05 | Webhook 발행 및 수신 | HTTP-12, HTTP-01 |
| E06 | 이벤트 기반 후속 작업 | JOB-10, JOB-02 |
| E07 | Outbox Pattern | JOB-07, JOB-10 |
| E08 | 이벤트 중복 처리 | JOB-01, JOB-10 |
| E09 | 이벤트 순서 보장 | JOB-10, RT-02 |
| F01 | HTTP API 호출 | HTTP-04, HTTP-11 |
| F02 | OAuth 기반 외부 서비스 연동 | HTTP-06 |
| F03 | 결제 시스템 | HTTP-09, APP-03 |
| F04 | 이메일 | HTTP-10 |
| F05 | SMS | HTTP-10 |
| F06 | Push Notification | HTTP-10 |
| F07 | 파일 업로드 및 다운로드 | HTTP-03, RT-05, RT-09 |
| F08 | Object Storage | RT-08, RT-09 |
| F09 | 외부 데이터 동기화 | APP-05, JOB-09 |
| F10 | 외부 API 실패 처리 | HTTP-11, JOB-07 |
| F11 | Timeout / Circuit Breaker | HTTP-11 |
| G01 | 파일 검증 | RT-05 |
| G02 | 이미지 처리 | RT-06, EXEC-12 |
| G03 | 문서 변환 | RT-06, APP-08 |
| G04 | CSV / Excel 처리 | RT-07, APP-08 |
| G05 | 대용량 파일 처리 | RT-08, RT-09, HTTP-03 |
| G06 | Streaming | HTTP-04, HTTP-05 |
| G07 | 파일 메타데이터 | RT-05, RT-09 |
| G08 | 접근 제어 | SEC-04, RT-05, RT-09 |
| G09 | 저장소 추상화 | RT-08 |
| H01 | WebSocket | RT-02, RT-04 |
| H02 | Server-Sent Events | RT-01, RT-02 |
| H03 | 실시간 알림 | RT-03, APP-07 |
| H04 | 실시간 데이터 변경 전달 | RT-01 |
| H05 | 구독 및 해제 | RT-01, RT-02 |
| H06 | 사용자별 이벤트 전달 | RT-03 |
| H07 | 연결 및 재연결 관리 | RT-02 |
| I01 | Logging | OPS-07 |
| I02 | Metrics | OPS-07, OPS-08 |
| I03 | Distributed Tracing | OPS-07 |
| I04 | Health Check | OPS-10, OPS-12 |
| I05 | Configuration | OPS-11 |
| I06 | Feature Flag | OPS-11 |
| I07 | 장애 복구 | OPS-04, OPS-09, JOB-07 |
| I08 | 실행 비용 제한 | EXEC-11, SEC-12 |
| I09 | Resource Quota | SEC-12, RT-09 |
| I10 | 운영 진단 | DATA-24, OPS-07, OPS-08 |
| I11 | 버전 및 호환성 관리 | OPS-01, OPS-02, OPS-06 |
| J01 | 정형화된 계약 탐색 | DX-01, DX-02 |
| J02 | 표준 기능 카탈로그 | DX-01 |
| J03 | 선언 메타데이터 | DX-02 |
| J04 | 타입 기반 호출 검증 | OPS-06, DX-02 |
| J05 | 사용 가능한 기능의 자동 발견 | DX-01 |
| J06 | 코드 생성 시 불필요한 선택 최소화 | DX-07, DX-08 |
| J07 | 선택적 정적 분석 | DX-05 |
| J08 | 선언 간 일관성 검사 | DX-04, DX-05 |
| J09 | 중복 구현 탐지 | DX-06 |
| J10 | AI가 생성한 로직의 검증 가능성 | DX-07, APP-10 |
