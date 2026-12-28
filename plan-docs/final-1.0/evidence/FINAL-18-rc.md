# FINAL-18 1.0 릴리스 후보 검증 (고정 SHA)

> Repository purification note: historical application-specific references were retired. Retained assertions describe historical design or evidence at the old revision, not current independent acceptance.

**이 문서는 출시 승인이 아니다.** 상태는 `RELEASE_BLOCKED`로 유지한다. 정식 패키지 이름 확정, 외부 registry 게시, 태그, 공개 출시는 소유자 승인 전 하지 않는다.

## 후보

| 항목 | 값 |
| --- | --- |
| 후보 SHA | `7262182bf2101ea18a723f4cb509225ca5d71cf7` |
| 고정 방법 | dispatch 직전 `origin/main`이 후보와 같음을 확인. 이후 RC가 끝날 때까지 main에 push하지 않음 |
| Rust | `rust-toolchain.toml` 1.101.0(모든 workflow가 `scripts/rust-toolchain.sh install`로 같은 원천을 따름) |
| 실행 | `release-candidate.yml` run 52109405033, `workflow_dispatch` |

## 결과

| 시도 | 결론 | 내용 |
| --- | --- | --- |
| 1 | failure | 37 job 중 `macos-platform-tests / macos-sandbox`, `ops-gaps / platform macos-15-intel`이 cancelled. 주석 "The job was not acquired by Runner of type hosted even after multiple attempts", "Due to capacity constraints, jobs targeting macOS arm64 runners may experience longer queue times". 단계가 하나도 실행되지 않음. 집계 job이 이를 정확히 실패로 판정 |
| 2 | failure | 같은 SHA에서 실패 job만 재실행. macos-15-intel success, macos-sandbox 다시 runner 미배정 cancelled |
| 3 | **success** | macos-sandbox success. 집계 `required (all workflows green on this SHA)` success |

최종(시도 3) 37 job: 36 success, 1 skipped(`worker-jobs-linux / crypto-compile-repair`, 집계 규칙이 정확한 이름으로만 허용하는 예외).

워크플로별 job 수: verify 2, release-gate 1, sdk-semantic-e2e 1, semantic-conformance 1, worker-jobs-linux 3, ops-gaps 7(service-postgres-17, service-mysql-84 + adapter_differential, sdk-parity, 플랫폼 ubuntu x64·arm64, macos-15, macos-15-intel), database-contracts 3(migration-large 포함), macos-platform-tests 1, cgroup 5, exec-resources 2, user-oauth 1, object-storage 1, brokers 1, concurrency-contracts 1, dependencies 1, deploy-checks 1, app-packages 1, historical application evidence (retired; not current proof)-parity 1, historical application evidence (retired; not current proof)-post-order 1, independent-consumers 1, 집계 1.

release-gate job은 커밋된 ref의 새 clone에서 full regression(fmt, clippy `-D warnings`, 전체 Rust·Node·Python 시험, pyright 필수), release 빌드와 SDK 묶음, checksum, 묶음 실행 smoke, 이전 릴리스(`4c27040`) 기준 업그레이드와 두 롤백을 실행한다.

## 같은 SHA의 다른 증거

- 수정 뒤 PostgreSQL long soak: `long-soak.yml` run 52109438384(같은 SHA, 190분, postgres) **PASS**. fault 37개(worker kill 13, DB kill 8, partition 8, graceful 재시작 4, crash 재시작 4), 294,118 시도 중 예기치 않은 오류 코드 0, 장애 창 밖 논리 실패 0, 창 안 실패 140/22,756(0.62%, 한도 5%), tenant 격리 위반 0. 정상 구간 p50/p95/p99: read 14/24/39ms, write 16/41/107ms, bundle 17/43/113ms, enqueue 26/49/225ms, job 완료 p99 3,887ms. 시작·끝 1/3 p50 drift 없음(enqueue 21→33ms, 한도 안). job 22,933개 전부 SUCCEEDED, 키당 행 정확히 1개. RSS 증가 A +292KiB, C -844KiB, fd 증가 0. DB 연결 최대 22(한도 48), 큐 깊이 최대 10.
- MySQL soak는 이 SHA에서 다시 돌리지 않았다. 직전 run 52083262543(b674298f)에서 PASS.
- 로컬 release gate: `beef74ba`에서 ALL STEPS PASSED(트랙 L). 후보 SHA와 다르므로 RC 근거로 쓰지 않는다.

## RC가 증명하지 않는 것

- 첫 Release의 아카이브 다운로드, `gh attestation verify`, `release.yml#build-cli`(glibc 2.34 상한, 컨테이너 안 1.101.0 설치 경로). 출시 workflow라 실행하지 않았다.
- Intel macOS의 worker sandbox(macos-platform-tests는 arm64에서만 돈다).
- 운영 Linux 서버 배포. Docker는 x64 CI 이미지와 로컬 arm64에서만 확인했다.
- 교차 공급자 독립 검증과 소유자 승인.
