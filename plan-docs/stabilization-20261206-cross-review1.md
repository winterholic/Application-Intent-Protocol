# 누적 안정화 교차 감사 1 (2026-12-06)

기준 main: 8f3c8f7e79bab393c92c9fc6a13ceee6d399ebf8. [이전 실행 안정화](stabilization-20261206-runtime2.md). 기능 확대보다 실제 빌드 및 기존 변경 검증 우선.

## 확인된 CI 실패와 수정
- macOS platform tests (job 145986431046), Deployment checks (145983934335), External brokers (145983934098), SDK semantic end-to-end (145983578928): spike-v11-dev-checks의 Rust edition 2021에서 let chain을 사용하여 컴파일 실패. Service semantic conformance (145984217982)는 같은 문법 오류와 rustfmt diff로 실패.
- 6f3b4ec0: edition 변경 없이 let-else/early continue로 수정. 위 service-flow 로그에 나온 Rust format diff 5개 파일에 반영. 이후 작업에서 추가된 파일/전체 rustfmt는 아직 확인되지 않음.
- 729570f1: malformed compose value wrapper는 기존 bad()가 WIRE.BAD_REQUEST를 반환하므로 회귀 기대값 수정. standalone Decimal fixture의 sdkImport/python 설정을 기존 matrix fixture와 동일하게 명시.
- 729570f1: standalone compose의 applied/created가 실제 배열인지 길이 사용 전에 검증하여 임의 object length에 따른 메모리 할당 및 예외 방지. 이전 bundle span 검증과 일관화. fake array length 회귀 추가.

## 실행 증거
- 6f3b4ec0의 transport.ts에서 validResultId/validWriteResponse 함수를 추출, TypeScript 타입 표기만 제거한 독립 JavaScript 실행으로 정상 standalone/bundle 및 malformed array/span 12건 통과. 전체 SDK의 통합 실행/타입 빌드는 아님.
- 6f3b4ec0 조회 시 16개 workflow queued. 이전 Verify의 core/head-fast 역시 runner 미할당/실행 단계 0. 이전 실패를 고쳤으나 신규 CI 성공은 아직 확인되지 않았다.
- 현재 container에는 Node 22 및 tsc는 있으나 cargo/rustc/rustfmt/psql 없음. git 직접 연결도 DNS 실패. 원격 커넥터로 작업.
- 새 구현 추가 중지. 최신 main 빌드, rustfmt, clippy, PostgreSQL 회귀 및 TS/Python SDK 통합 결과를 확보하고 실제 실패를 우선 수리. 우선순위: 공유 PK upgrade/DDL 검사, standalone Decimal, policy advice, compose, nested job auth, idempotency claim 및 mixed identity effect. 이전 커밋의 실패가 반복되는 경우 수정 SHA 포함 여부 확인 후 판단. 정책 결정/출시/게시/운영 DB 변경 없음.
