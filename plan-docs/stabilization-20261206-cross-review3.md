# 누적 안정화 교차 감사 3 (2026-12-06)

기준 main: cfe69c43da0a4965fe545770a8b33a405d50ff8c. 이전 [교차 감사 2](stabilization-20261206-cross-review2.md).

- 최신 main 16개 workflow queued. 문법 수정 SHA 이후의 성공/실패는 아직 확인되지 않음. 최근 완료한 macOS, SDK E2E, service conformance 실패는 모두 이전 SHA의 Rust 2021 let-chain/format 오류를 반복. 재실행 요청하지 않음.
- SDK response validator: 실제 PostgreSQL apply/bundle/compose 결과 생성 코드를 확인. apply 하나는 applied 하나, create 하나는 created 하나, compose transition 하나는 applied 하나, compose create는 대상 ID마다 하나 생성. 성공 결과가 요청한 수/순서/리소스에 정확히 대응해야 한다. 가짜 성공 shape, 누락, 잘못된 생성 resource, 유효한 partition처럼 보이는 잘못된 span을 미확정으로 처리. 응답 길이 밖으로 배열 할당/반복하지 않음. 기존 legacy no-compose/no-ops 응답 유지.
- 새 mock SDK 회귀 시험 추가. 원격 소스에서 실제 함수들을 추출하여 TS 타입 표기만 제거한 JS 독립 검사 19/19 통과. 전체 SDK/PG 시험이나 tsc는 미실행.
- 로컬 cargo/rustc/rustfmt/psql 없음. 신규 기능 개발 및 출시/패키지 게시/운영 DB 변경 없음.
- CI 병목: Verify는 SHA별 concurrency group이라 연속 main push마다 별도 실행됨. 모든 워크플로의 취소/보존 정책 변경은 별도 결정. 이번에는 단일 커밋으로 변경과 기록을 함께 반영.
