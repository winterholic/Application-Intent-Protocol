# EXEC-11: 확장 실행 자원 제한(cgroup, Bubblewrap) 증명 결정

상태: 새 계약 없음. 기존 `cgroup_root`/`resource_limits`의 Linux 실행 증거를 CI에 추가했다. 승인: 창시자 2026-12-27(담당 에이전트가 결정).

## 증명한 것

- 실제 cgroup v2(위임된 systemd scope, `cpu memory pids`)에서 Node와 Python worker의 메모리 폭주(256MiB 제한), 스레드 폭탄(`pids.max`), 비정상 종료가 모두 한 효과를 이미 커밋한 job을 `FAILED`로 끝내고 커밋한 효과는 정확히 한 번 남는다.
- 오류가 반복돼도(10회 연속 exit 뒤 정상 job 성공) worker 슬롯이 새지 않는다. 서버 종료 뒤 worker 프로세스, cgroup 하위 디렉터리, DB 연결이 기준선과 같다.
- 스레드 폭탄은 런타임에 따라 두 결과가 정상이다. Python은 생성 실패를 처리하고 제한보다 적게 시작한 채 성공하고, Node는 스레드 생성 실패에서 죽어 `WIRE.WORKER_FAILED`가 된다. 어느 쪽이든 제한이 폭탄을 막았고 효과는 보존되었다.

## 기각한 대안

CI에서 `Isolation::None`으로 cgroup만 검증하기: Bubblewrap과 cgroup의 상호작용(운영 기본 구성)을 놓친다. cgroup 증명도 기본 격리 아래에서 실행한다.

## 한계

GitHub 호스트 runner의 cgroup v2 위임에 의존한다. cpu 쿼터의 정확도(처리량 비율)는 측정 대상이 아니다. 설정만 검증하고 CPU 시간 공정성은 주장하지 않는다.
