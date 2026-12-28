# FINAL-16 독립 구현에서 나온 결함·빈틈 처리 (Track I)

> Repository purification note: historical application-specific references were retired. Retained assertions describe historical design or evidence at the old revision, not current independent acceptance.

원천: `/Volumes/Backup/projects/aip/wt/final16-set1-notes.md` 3, 4절. 각 후보를 코드와 문서로 먼저 확인하고, 재현 시험을 쓴 뒤 처리했다. 환경: macOS arm64, PostgreSQL 17(임시, 포트 55791), `CARGO_TARGET_DIR=/Volumes/Backup/projects/aip/aip-target-final-d`. 머신 부하가 높았다(load average 50~80).

| # | 항목 | 결과 | 근거(시험·명령, 커밋) |
| --- | --- | --- | --- |
| 1 | 읽기 확장 실패에 `developer_diagnostics` 원인 없음 | 고침 | 쓰기 확장과 같은 `cause`/`detail`을 읽기 확장(`/extension`)에도 붙였다. 요청 로그의 `cause`는 설정과 무관하게 남는다. `read_extension_diagnostics_http`: 1 passed(Node·Python, 개발/운영 모드), `wire_codes` golden 11 passed. `7a687919` |
| 2 | 확장 `access` 누락을 check가 못 잡음 | 고침(경고) | `aip service preflight --config`가 worker 모듈을 읽어 문자열 상수로 쓴 `ctx.data.read/apply/create`가 `access`에 없으면 `EXTENSION_ACCESS_UNDECLARED` 경고. 동적 이름·헬퍼·주석·문자열 안은 보지 않아 오탐이 없다(단위 3 passed, `crates/aip-cli/tests/preflight.rs` 11 passed). `check`/`--dev-checks`는 worker 디렉터리를 모르므로 바꾸지 않았다. `c20bcb9c` |
| 3 | 확장·전이 이름 충돌, 예약 이름 규칙 문서 없음 | 고침(문서화+진단 메시지) | `DEF.AMBIGUOUS_NAME`(필드 `actor`)과 `DEF.DUPLICATE`(전이 대 확장)에 이유와 고치는 법을 메시지에 추가, `spec/definition-syntax.md`·`definition-diagnostics.md` 재생성(`AIP_UPDATE_GOLDEN=1 ... --test diagnostics`), 카드의 `access`에 `read.R`·`create.R` 추가. 시험 `a_reserved_or_shared_name_says_why_and_how_to_repair`, v1-fixture 전체 통과. `2ee240c1` |
| 4 | 확장에 `ctx.actor` | 고침(additive, 실험적 ABI) | `ctx.actor = {id}`(id wire, UUID actor는 공개 uuid), 읽기·쓰기 확장만 값이 있고 job·operation·stream은 null. 권한을 늘리지 않는다(모든 ctx 호출은 호출자 정책 그대로). `extension_actor_http`: 1 passed(Node·Python, 읽기·쓰기·operation, 행 정책 유지), v4-worker `abi_contract`·`abi_protocol`·`worker_ctx_types`·`write_ctx_key_and_rejection`·`python_frame_limit.py` 통과. `28240594` |
| 5 | 확장 호출마다 worker 새로 시작(140~170 ms) | 문서화(측정) + 결정 필요 | 구조는 의도다(호출자 사이 모듈 전역 상태 격리). 측정(`tools/measure_worker_boot.py`, 중앙값): Node 기본 부팅 99 ms, worker 부트스트랩 포함 102 ms, 샌드박스 +5 ms. Python 기본 26 ms, worker 69 ms(`import asyncio`만 67 ms). 즉 시간은 런타임 부팅이고 우리 코드 몫이 아니다. 읽기 확장은 이미 worker 시작을 DB 사전 조회와 겹친다. 쓰기 확장은 멱등 확인 뒤 시작(확인은 몇 ms, 앞당기면 재생 응답에서 worker를 버려야 함). 시도했다가 버린 것: Node `--no-experimental-fetch`는 일부 시험 측정에서 -50 ms처럼 보였으나 Node 26이 flag를 거부해 worker가 뜨지 않은 것이었고(`node: --no-experimental-fetch is an invalid negation`), 되돌렸다. 코드 변경 없음. 결정은 아래 |
| 6 | 쓰기 확장 ctx 호출 상한 설정 | 고침 | `limits.write_calls`(기본 20, 1~200, 범위 밖은 시작 거부). `write_extension_call_limit_http`: 1 passed(20/21, 50/51, 200/199, Node·Python, 초과 시 `cause` `ctx.apply.call_limit`), `aip-service` 단위 108 passed. `b9fcfc84` |
| 7 | 관리형 `ctx.http.call`의 재시도 backoff, Idempotency-Key, HTTPS | 문서화 + 결정 필요 | 사실 확인: `ctx.http.call`은 스스로 재시도하지 않고 재시도는 job 단위(기본 1초에서 두 배, 최대 30초, `ctx.retryLater({afterMs})`는 1초~1시간). `Idempotency-Key`는 서버가 `sha256("aip-effect:<endpoint>:<run id>:<effect key>")`로 만들며 값·헤더 이름을 고를 수 없다. HTTPS는 필수이고 `allow_loopback`의 loopback http만 예외. 설정을 더하지 않고 `MANAGED-EXECUTION.md` "외부 HTTP 호출의 HTTPS, 멱등 key, 재시도"에 문서화. 코드 변경 없음. 결정은 아래. `4a154add` |
| 8 | TS SDK 발견성 | 고침(문서) | `SDK.md`에 "SDK 없이 HTTP로 직접 호출하기"(헤더 `x-aip-contract`, 경로 `/read` `/apply` `/extension` `/operation` `/status` `/capabilities` 본문 표)와 "TypeScript SDK를 처음 받는 방법", `INSTALL.md`에 저장소 checkout에서 tarball 만드는 순서(`package.mjs`, `build-sdk.mjs`+`npm pack`)와 registry 게시 전에는 `npm install @aip/sdk`가 안 됨을 명시. `doc-drift`: 7 passed. `4a154add` |
| 9 | 한도·함정 문서 한곳에 모음 | 고침(문서) | `OPERATIONS.md` "기본 한도와 자주 만나는 함정": 기본 한도 표(workers 4, per_principal_workers 2, 인바운드 분당 600, `job_calls` 64, `write_calls` 20 등), 함정 1(ctx 오류를 잡아 `ctx.reject`로 바꾸면 `WIRE.EXTENSION_ERROR`, 올바른 방법 예), 함정 2(웹훅 접수 응답 고정 모양 202 `{"ok":true,"id","state"}`와 오류 표, 근거 `triggers.rs`), 함정 3(access 경고). `4a154add` |
| 10 | 요구사항에서 기능 찾기, migrate 흐름 | 고침(문서) | `GETTING-STARTED.md` 앞부분 "요구사항에서 기능 찾기" 표(정기 실행, 시간 기반 전이, webhook 수신, 후속 알림, 외부 알림·재시도, 멱등, 동시성 충돌, 파일, 실시간, 확장)와 "시험용 시계와 초기화 명령은 없다"(실제 CLI에 없음을 `aip service --help`로 확인, 권장 방법 포함), "정의를 바꿀 때(개발 흐름)" `check` → `migrate` 계획 → `--apply` → `gen`. `FEATURE-CATALOG.md`는 생성기(`tools/feature_catalog_doc.py`) 머리글에서 이 표로 안내하고 `--write` 후 `current`. 새 CLI 명령 없음. `doc-drift` 7 passed, `doccheck` 0 finding. `4a154add` |

## 결정이 필요한 것(권고 포함)

1. **대기용 worker 풀(항목 5).** 호출에 배정되기 전까지 상태가 없는 worker를 미리 띄워 두면 부팅 시간(Node 약 100 ms)을 호출 경로에서 뺄 수 있다. 격리는 유지된다(배정된 호출 하나가 끝나면 폐기). 대가는 상시 프로세스·메모리와 `limits.workers` 계산이다. `STARTUP-EXPERIMENT.md`의 "상시 pre-warming을 넣지 않는다"와 충돌하므로 새 증거 없이 넣지 않았다. 권고: 1.0에서는 넣지 않고, 지연 목표가 생기면 `workers.warm_spares`(기본 0) 선택 설정으로 따로 평가.
2. **짧은 재시도 간격과 사용자가 정하는 Idempotency-Key(항목 7).** 재시도 대기 하한이 1초라 "200 ms 간격" 같은 요구는 못 담는다. 헤더 값은 run·effect key에서 파생되어 provider가 원본 메시지 id를 요구하면 맞지 못한다. 둘 다 안전 규칙(재시도 폭주 방지, key 충돌 방지)과 얽혀 있어 임의로 풀지 않았다. 권고: 지금은 유지하고 문서화한 우회(`afterMs`, 업무 데이터의 id)를 쓰게 한다. 필요가 반복되면 endpoint 설정 `idempotency_header`(이름만, 기본 `Idempotency-Key`)를 additive로 추가한다.
3. **상승 권한 `ctx.actor`(항목 4).** 확장이 호출자 id를 아는 것은 additive로 넣었다. 확장이 행 정책을 우회해 읽는 서비스 계정 권한은 인가 모델 변경이라 넣지 않았다. 권고: 별도 설계 문서로 시작한다.

## 실행하지 않은 검증

- Linux(bubblewrap) 격리 경로의 worker 부팅 시간: macOS에서만 측정. 확인 필요.
- MySQL 어댑터에서 `ctx.actor`·읽기 확장 `cause`: PostgreSQL 경로만 시험했다. MySQL 어댑터 코드는 같은 `Worker` 함수를 쓰는 지점만 바꿨고 MySQL 통합 시험은 실행하지 않았다.
- `release-candidate.yml` 등 금지된 워크플로, 전체 workspace 시험: 실행하지 않았다.
- `plan-docs/check_plan_docs.py`의 기존 외부 링크 오류([historical source retired] 경로)는 이 작업과 무관한 선재 오류다.
