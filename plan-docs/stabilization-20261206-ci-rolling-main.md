# CI rolling main 검증 정책 (2026-12-06)

> Repository purification note: historical application-specific references were retired. Retained assertions describe historical design or evidence at the old revision, not current independent acceptance.

> **역사 기록 (2026-12-12 갱신):** 자동 main/PR 트리거는 창시자 승인으로 `57d6c978`에서 수동 개발 검증으로 전환됐다. 아래는 12월 6일 당시 정책이다. 현행 정책은 [검증 안내](../product/VALIDATION.md#개발-중-ci-실행-정책-2026-12-12)를 따른다. 동일 SHA candidate 검증 및 출시 승인 조건은 유지한다.

기준 main: 44340adf1e547e246f9531bf5d7115070cc71efc. 앞선 [교차 감사](stabilization-20261206-cross-review3.md)에서 확인한 실행 적체 개선.

## 원인과 변경
- 변경 전 조회: main push workflow queued 165, in_progress 23. 최신 SHA에는 16개 queued. 각 SHA마다 독립 concurrency group이어서 연속 push가 앞선 main 실행을 대체하지 못함.
- release-candidate가 호출하는 16개 main push 워크플로에서만 자동 main push를 workflow별 공통 push-main lane으로 통합. 새 push가 동일 lane의 대기/실행 작업을 대체한다. 모든 main push trigger와 기존 path filter, 테스트 명령, job, 권한은 그대로.
- PR 그룹은 PR ref별 유지. 기존 PR 실행 취소 정책을 유지한다([historical source retired] 두 워크플로는 false). 수동 dispatch, schedule, non-main push 및 RC에서 호출된 workflow는 run id/attempt로 분리하여 rolling main과 충돌하지 않는다.
- release-candidate.yml, release.yml, independent-consumer-rc.yml, concurrency-exploration.yml은 변경하지 않음. release-candidate의 SHA별 그룹, required의 모든 job success 및 동일 SHA 검증, 실제 publish 승인 조건을 유지.
- 취소된 main SHA는 검증 통과가 아니다. 해당 SHA의 증명이 필요하면 release branch/tag의 candidate 또는 별도 dispatch로 증명해야 한다. 과거 모든 main SHA를 자동으로 끝까지 검증하던 정책은 최신 main 우선으로 변경.
- 기존 SHA별 그룹에서 이미 등록된 run은 새 그룹으로 이동하지 않는다. 기존 165개 대기를 자동 정리한다고 주장하지 않으며 직접 취소 권한 도구도 없음. 별도 API 쓰기 권한을 부여하는 workflow를 만들지 않음.

## 검증
- 기존 product.tests.test_release_candidate_required의 모든 SHA 완료 강제 조건을 main 전용 취소 정책 검사로 대체. RC exact-SHA 및 무게시 검사는 유지. main trigger 불변, event별 그룹 분리/고유 prefix, 기존 PR 취소 정책 및 RC branch/tag 범위 검사 추가.
- 실제 GitHub Actions에서 취소되는지 관측해야 한다. 새 CI 실행 전에는 큐 감소율/시간 절감 실측이 없다.
- 출시, 패키지 게시, 운영 DB 변경 없음.
