# 누적 안정화 교차 감사 2 (2026-12-06)

기준 main: 4ae7c45fe826149d40d15407aaa7600c785b1f60. 이전 [교차 감사 1](stabilization-20261206-cross-review1.md).

## 반영
- 0ef84bcc: 중첩 job의 authorize_chain 회귀가 GenericClient를 구현하지 않는 OwnedConnection 자체를 전달하던 오류 수정. 기존 연결 래퍼를 deref하여 실제 Client 전달. 테스트만 변경, 실행 권한 정책은 변경하지 않음.
- 0ef84bcc: 외부 write access 회귀의 mock host가 외부 호출도 기록하도록 수정. 실제 host에 잘못 전달된 호출을 감지할 수 있게 한다.
- 0ef84bcc: 이전 포맷 수정 SHA 이후에 확인된 service-flow (job 145986431606)의 추가 rustfmt diff 반영. 직접 멱등 claim 코드 및 경쟁 시험의 명백한 포맷 불일치도 정리.

## CI 증거 및 제한
- Concurrency contracts: 09a7dfc8 (run 47618570693), b05ed914 (run 47619275756) success. 두 결과 모두 642b3bbe의 직접 멱등 claim 및 72c4549e의 혼합 identity 수정 이전 결과임. 최신 경합 회귀 통과로 해석하지 않는다.
- 이전 실패 SHA에서는 여전히 Rust 2021 let-chain 오류와 포맷 문제가 보고된다. 수정 SHA 6f3b4ec0과 이번 코드 SHA 0ef84bcc는 각각 조회 시 16개 workflow queued. 수정 이후 실제 컴파일 결과 없음.
- 로컬 cargo/rustc/rustfmt/psql 부재를 다시 확인. 빌드/PG 테스트를 실행했다고 주장하지 않는다.
- 공유 PK/DDL 검토: metadata의 조건부 actor table 이름과 SQL generator의 jobs/files/events CREATE TABLE IF NOT EXISTS 정규화는 앞선 충돌 검사와 일치함. 단, UUID shared PK의 다단계 참조에서 sema가 직계 대상의 id 타입만 읽는 별도 문제를 확인. 기존 facts/외부 채택 및 migration digest에 영향이 있으므로 이번 검증 패키지에서 변경하지 않음.
- 추가 CI dispatch/re-run을 하지 않음. 대기 중인 신규 SHA 검증을 기준으로 후속 수리할 것. 최신 전체 rustfmt/clippy/PG17 통합 검증은 미완료.

출시, 게시, 운영 DB 변경 없음.
