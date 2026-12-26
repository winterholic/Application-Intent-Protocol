# EXEC-12: 특수 알고리즘(패키지) 격리 결정

상태: 새 계약 없음. 서드파티 패키지를 쓰는 extension의 격리 증거와 운영 지침. 승인: 창시자 2026-12-27(담당 에이전트가 결정).

## 증명한 것

실제 numpy(venv를 `runtime_executable`로 지정)와 simple-statistics(`node_modules`를 확장 옆에 복사)를 durable job extension으로 기본 격리 아래 실행했다. 정확한 커널 값(제곱합 2000 = 2668667000), 호스트 비밀 미노출, 소켓 연결 불가, 패키지 트리 쓰기 불가, 호스트 환경 변수 미노출, 실행 뒤 worker 프로세스 없음, 그리고 패키지가 없는 런타임은 경로·Traceback·패키지 이름 없이 닫힌 실패가 됨을 확인했다. `Isolation::None`으로 바꾸면 같은 테스트가 호스트 비밀 노출로 실패함을 변형 실험으로 확인했다.

## 도입하지 않은 것

패키지 트리의 내용 digest(lockfile 검증)를 구현 digest나 시작 검사에 넣는 방식은 도입하지 않았다. 수천 파일과 수백 MiB를 서비스 시작과 job 수락마다 해시하는 비용, 재현성 없는 native 확장(`.so`), 플랫폼별 wheel 때문에 단순 해시가 거짓 불일치를 만들기 쉽다. 현재 계약은 배포자가 lockfile과 immutable 배포로 고정하는 것이다(MANAGED-EXECUTION.md 명시). 필요해지면 별도 결정으로 `read_only_paths` 매니페스트 검증을 설계한다.

## 호환성과 보안

변경 없음. 증거는 Linux Bubblewrap와 cgroup CI(`exec-resources.yml`)에서 실행한다.
