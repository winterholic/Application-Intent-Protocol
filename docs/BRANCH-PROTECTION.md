# 브랜치 보호와 수동 CI 검증 정책

2026-12-12 확인: main의 GitHub API branch metadata는 `protected: false`이며 별도 protection 상세 endpoint는 연결 권한 제한으로 확인하지 못했다. 이 문서는 **권장 설정과 실행 계약**이며 GitHub 설정 변경이 아니다.

## 현재 개발 정책 (창시자 승인, 2026-12-12)

- 일반 main push/PR에서는 전체 CI를 자동 시작하지 않는다. 독립적인 작업의 집중 검증과 커밋·푸시는 유지한다.
- 큰 작업 묶음의 전체 검증은 `gh workflow run release-candidate.yml --ref main`으로 실행한다. 20개 필수 workflow의 동일 SHA 성공 및 required job 성공을 증거로 기록한다.
- 이전 검증 성공 SHA, 현재 main SHA, 취소/실패/미실행 상태를 구분한다. 검증 전 main을 출시 가능한 상태로 취급하지 않는다.
- 현재 main에 PR마다 필수 status check를 요구하도록 설정하면 수동 전환 정책과 충돌하여 병합이 막힐 수 있다. 출시 검증을 생략하기 위한 우회도 허용하지 않는다.
- 의존성 취약점 및 탐색적 동시성 주간 일정, candidate 실행(수동 `workflow_dispatch`만. `release/**`와 `v*` 태그 push는 시작하지 않는다), 실제 태그 배포 및 environment 승인 조건은 별개로 유지한다.

## 보호 설정 권장 사항

| 설정 | 현재 개발 단계 권장 |
|---|---|
| Block force pushes / Restrict deletions | 이력 보존을 위해 권장 |
| Require a pull request before merging | 협업/검토 요구가 생기면 소유자가 결정 |
| Require status checks to pass | 수동 실행 정책에 맞춘 별도 gate 설계 전에는 기존 자동 PR check를 필수로 추가하지 않음 |
| Require branches to be up to date | PR 보호 정책 도입 시 선택 |
| Require linear history | 기존 이력 방식에 맞춰 선택 |
| Tag protection/ruleset (v*) | 태그 생성·삭제를 소유자로 제한 권장 |

## 출시 전 필수 검증

[검증 정책](../product/VALIDATION.md), [릴리스 게이트](../product/RELEASE-GATE.md), [Release candidate](../.github/workflows/release-candidate.yml)의 `required (all workflows green on this SHA)`를 기준으로 삼는다. 취소/누락/실패/다른 SHA의 성공은 해당 출시 후보의 통과가 아니다. release workflow 수동 실행은 dry-run이며 게시가 아니다. 출시, 태그 및 npm/PyPI 게시에는 별도 승인과 실제 출시 gate가 필요하다. 현재 RELEASE_BLOCKED를 유지한다.

이전 자동 PR/main 보호 제안은 [12월 6일 rolling main 기록](../plan-docs/stabilization-20261206-ci-rolling-main.md)과 Git 이력에 보존한다.
