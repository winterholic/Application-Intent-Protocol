# FINAL-14 패키징·설치·템플릿 검증

> Repository purification note: historical application-specific references were retired. Retained assertions describe historical design or evidence at the old revision, not current independent acceptance.

Track D, 2026-12-27. 구현 커밋 `d08291dd`, `fd59e043`와 뒤따른 doc-drift 확장 커밋(모두 main에 push됨). 정식 패키지 이름 확정과 외부 registry 게시는 하지 않았다.

## 원래 문제와 재현

1. 문서가 가리키는 것이 실제와 어긋나도 잡는 장치가 `aip` 코드 블록(`doc-aip-examples`)뿐이었다. 명령·flag·링크·경로·오류 코드는 사람이 봐야 했다. 새 시험을 만들어 돌리자 즉시 2건이 나왔다: `product/GENERAL-UPDATE.md:82`의 `LIMITS.md#e3-계산-집계-불가`(실제 제목은 `E3. 계산 집계의 제한`이라 앵커가 죽음), 그리고 이 작업 중 내가 쓴 경로 오기.
2. "기존 DB 채택(introspect)" 예제와 문서가 없었다(FINAL-12 참조).
3. 예제 `examples/*/app.aipoc`은 PoC 언어다. 제품 정의(`.aip`)가 아니다.

## 변경

- `product/tests/doc-drift.test.mjs`(7개 시험, `tools/verify.sh`에 등록): `README.md`와 `product/*.md`에서 (1) fenced sh 블록과 인라인 코드의 `aip ...` 명령(약 170줄)이 빌드된 CLI의 실제 하위 명령과 flag를 쓰는지, (2) 상대 링크, `#앵커`(GitHub slug 규칙), 인라인 코드의 저장소 경로가 존재하는지, (3) 셸 명령이 이름 붙인 저장소 경로가 존재하는지, (4) `WIRE.`/`DEF.`/`CLIENT.` 코드가 `aip diagnostics --json`에 있는지. 추출기를 따로 시험하고 개수 하한(`>= 100` 명령, `>= 500` 참조)으로 "아무것도 못 찾아서 통과"를 막는다. 아직 없는 파일로의 링크는 `PENDING_LINKS`에 넣고, 파일이 생기면 시험이 실패해 항목 삭제를 강제한다(실제로 FINAL-01 증거 문서가 들어와 한 번 작동했다).
- 음성 대조: `product/INSTALL.md`에 존재하지 않는 flag, 링크, 경로, 코드를 임시로 넣자 4종 모두 줄 번호와 함께 실패했고 되돌렸다.
- `product/GETTING-STARTED.md`: 기존 DB 채택 절, `workers` 안내, 재실행 날짜. `product/examples/adopt-legacy-shop/{legacy.sql,app.aip}`와 `product/tests/adopt-existing-db.test.mjs`.
- `product/GENERAL-UPDATE.md`: 죽은 앵커 수정.

## 문서를 글자 그대로 따라 한 결과

macOS arm64, PostgreSQL 17, Node 26.9, release 빌드로 만든 묶음(`package.mjs`: 9개 파일, `bin/aip`, `sdk/aip-sdk-1.0.0.tgz` 포함).

| 단계 | 결과 |
|---|---|
| `aip --version` | `aip 1.0.0` |
| `node scripts/check-versions.mjs --npm-tarball ... --wheel ...` | `{"ok":true,"version":"1.0.0","pythonVersion":"1.0.0",...}` (CLI, npm tarball, wheel이 같은 버전) |
| 1 토큰, 2 `check`·`init`, 3 데이터·`principal bind` | 문서와 같은 출력. `{"affected":1,"ok":true}` |
| 4 `gen`, `serve`, `/ready`, `/read`, `/apply` | `{"ok":true,"status":"ready"}`, 행 `[{"checked":false,"id":"11","title":"First event"}]`, `{"changed":["11"],"ok":true,...}` |
| 5 TS SDK(`npm install --offline` tgz, `node app.ts`) | `[ { checked: true, id: '11', title: 'First event' } ] { changed: [], ok: true, ... unchanged: [ '11' ] }` (문서가 "정상"이라고 적은 두 번째 실행 결과) |
| 5 Python(`call.py`) | `[{'checked': True, 'id': '11', 'title': 'First event'}]`와 `unchanged: ['11']` |
| `product/python/README.md`의 타입 예제 | 실행 결과 `[{'id': '11', 'title': 'First event'}]`, 이어서 `mypy --strict`: `Success: no issues found in 2 source files` |
| 기존 DB 채택(새 절) | `introspect` → 초안 `check` 통과 → 검토한 정의로 `adopt-external` 계획(`businessDDL: []`) → `--apply <digest>` → `provision` → `principal bind` → `serve` → 읽기는 본인 주문 1건만, `Orders.cancel`이 `shop_legacy.orders`를 직접 갱신 |
| 최소 템플릿·worker 템플릿 | `templates.mjs run`: order-compose 3/3, order-extension 3/3(worker 포함), private-notes 7/7, ranked-trades 3/3, stock-ledger 7/7, visit-counter 5/5 |

INSTALL.md의 아카이브 다운로드 URL은 첫 Release 뒤에야 존재하므로(`TBD`) 따라 하지 못했다. 같은 구성의 묶음은 `package.mjs`로 만들어 위 표를 실행했다.

## 실행한 시험 결과

- `node --test product/tests/doc-drift.test.mjs`: pass 7, fail 0. `doc-aip-examples`: 통과.
- `node --test product/tests/adopt-existing-db.test.mjs`(PG17): pass 1, fail 0(만든 DB는 시험이 지운다. 남은 `aip_test_adopt%` 없음).
- 같은 묶음: `package-boundaries`, `templates`, `author-workflow`, `author-loop`, `sdk-package`, `sdk-type-rejection`, `fresh-checkout`(새 clone에서 모든 템플릿 README 명령 실행): 29 pass, 0 fail.
- `examples/*/app.aipoc`: README의 [historical source retired], `aip core ... --digest`가 실제로 동작(`0 error(s)`, `sha256:...`)하고, 네 예제는 `aip-cli`의 `golden`, `codes`, `conformance`, `core_ir` 시험이 읽는다(`cargo test -p aip-cli` 통과). 제품 경로 예제는 `product/templates/`와 `product/examples/`다.

## 미실행·한계

- Linux 미실행. 새 시험 3개(`doc-drift`, `adopt-existing-db`, `python-type-rejection`)는 `tools/verify.sh`에 있어 `verify.yml`(약 45분) 실행 때 Linux에서 돈다. 단독 workflow가 없어 따로 dispatch하지 않았다. 필요하면 메인이 `verify.yml`을 한 번 dispatch한다.
- `scripts/build-python.sh`의 오프라인 경로(`--wheelhouse`, `--no-isolation`)는 실행하지 않았다. wheel은 `python -m build`로 만들었다.
- `Intel macOS`, `Linux aarch64`, Docker 이미지(`DOCKER.md`)는 확인하지 않았다.
- 문서 안의 서술형 주장(수치, 날짜, "확인했다")은 자동 검사 대상이 아니다. 시험이 보는 것은 명령, flag, 링크, 앵커, 경로, 오류 코드다.

## 2차 (2026-12-27, b9fcfc84)

Track J. 1차의 "미실행·한계" 4건(Docker 이미지, Intel macOS·aarch64 Linux, 오프라인 wheel 경로, 설치 절차)을 `b9fcfc84`에서 실행했다. 코드 결함은 찾지 못했고 문서만 한 곳(`product/DOCKER.md`의 검증 기록) 고쳤다. 정식 이름 확정·registry 게시·Release는 하지 않았다.

### 1. Docker 이미지 (`product/DOCKER.md`, `product/deploy`)

**Linux arm64, 로컬.** 호스트는 macOS의 OrbStack(aarch64 Linux VM, Docker 29.4.0). macOS 바이너리는 못 쓰므로 `rust:1.98.1-bookworm` + Node 26 builder 컨테이너(`aip-claude-final-j-build`) 안에서 DOCKER.md가 요구하는 "같은 OS/CPU에서 생성한 패키지"를 만들었다.

| 단계 | 명령(요약) | 결과 |
|---|---|---|
| 패키지 | 컨테이너 안 `node product/tools/package.mjs --manifest <app> --out ...` → `app-deploy.mjs install --out ...` | `BUILD.json`: `target aarch64-unknown-linux-gnu`, `profile release`, `engine_version aip 1.0.0`. `bin/aip`는 `ELF 64-bit ... ARM aarch64` |
| 이미지 | `docker build --file deploy/Dockerfile --tag ... .` | `RUN node tools/app-deploy.mjs check`: `{"ok":true,"action":"check",...}`, 이미지 `Config.User 10001:10001`, `Architecture arm64` |
| 사전 검사·초기화 | 일회성 컨테이너 `... image preflight|init --config /run/aip/service.json` (read-only, cap-drop ALL, no-new-privileges, host network, operator 디렉터리 read-only mount, DSN은 환경으로) | `{"ok":true,"action":"preflight",...}`, `{"ok":true,"action":"init",...,"schema":"aip_docker_final_j"}`. `principal bind` `{"affected":1,"ok":true}` |
| 기동 | `docker run -d --init <같은 보안 옵션> image` | `/ready` `{"ok":true,"status":"ready"} [200]`, `/health` `{"ok":true,"status":"live"} [200]`, 컨테이너 `HEALTHCHECK` 몇 초 뒤 `health=healthy` |
| 읽기·쓰기 | 개발 토큰(`dev-jwt.mjs`)으로 `/read`, `/apply` | 읽기 `"rows":[{"checked":false,"id":"11"}]` → `apply` `{"changed":["11"],"ok":true,...}` → 읽기 `"checked":true` |
| 종료 | `docker stop` | 0.48초, `exit=0`. 로그 `{"event":"shutdown_draining","graceMs":15000,...}`, `{"drained":true,"event":"shutdown_complete",...}`, `{"event":"stopped","ok":true}` |
| 재생성 | 같은 이미지·설정으로 새 컨테이너 | 읽기 `checked:true` 유지, 같은 key로 `apply` `"replayed":true`. DB·설정은 컨테이너 밖에서 보존 |
| Compose | `docker compose -f deploy/compose.yaml config --quiet`, `up -d`, `stop`, `down` | `config-ok`, `/ready` 200, `mem=536870912 pids=128 log=local netmode=host`, stop `exit=0` |
| 컨테이너 안 Bubblewrap 탐침 | `docker exec ... bwrap --unshare-user --unshare-net --ro-bind / / -- /bin/true` | `exit=1`, `No permissions to create a new namespace`. DOCKER.md의 "worker는 지원 조건 미충족" 서술과 같다 |

문서와 다른 점은 없었다. 두 가지는 기록한다. (a) `--network host`가 OrbStack에서는 VM의 loopback을 쓰는 컨테이너가 macOS 쪽 `127.0.0.1`에서도 보이게 해 DB(`127.0.0.1:55811`)와 서비스(`127.0.0.1:8080`) 접근이 됐다. DOCKER.md가 Docker Desktop의 host network를 검증 범위 밖으로 둔 것과 별개의 호스트 종류이며 운영 Linux 서버 증거가 아니다. (b) Docker 29의 `docker stop --time`은 deprecated(`--timeout` 사용)이다. 문서는 `docker compose stop`만 쓰므로 고칠 것이 없다.

**Linux x64, CI.** `app-packages.yml` run [52081282339](https://github.com/winterholic/Application-Intent-Protocol/actions/runs/52081282339), SHA `b9fcfc84f0b15399b32d1ef0145ebef70961966f`, job `release-packages`(ubuntu-24.04) success. 이 workflow의 마지막 단계가 `AIP_TEST_APP_DOCKER=1 node --test product/tests/app-deploy-live.test.mjs`다.

```
relocated package: init, authenticated HTTP read/apply, SIGTERM, restart, wrong digest refusal, migration, preserved row/idempotency PASS
Container Bubblewrap namespace prerequisite only: exit=1; ... stderr=bwrap: No permissions to create a new namespace ...
Linux app image: build, non-root/read-only/cap-drop, ready, authenticated read, SIGTERM, recreate, external DB/config preservation PASS
ℹ pass 1 / ℹ fail 0
```

같은 run의 앞 단계: 버전·릴리스 도구 `pass 27 fail 0`, 패키징 경계 `pass 203 fail 0`, 재배치 패키지·설치 SDK `pass 1 fail 0`.

### 2. 플랫폼 workflow 재실행 (`--ref main`, SHA `b9fcfc84f0b15399b32d1ef0145ebef70961966f`)

| workflow | run id | 결론 | 비고 |
|---|---|---|---|
| `ops-gaps.yml` | [52081279654](https://github.com/winterholic/Application-Intent-Protocol/actions/runs/52081279654) | success | 7개 job 모두 success: `platform ubuntu-24.04`, **`platform ubuntu-24.04-arm`**, `platform macos-15`, **`platform macos-15-intel`**, `service-postgres-17`, `service-mysql-84`, `sdk-parity` |
| `app-packages.yml` | [52081282339](https://github.com/winterholic/Application-Intent-Protocol/actions/runs/52081282339) | success | 위 Docker 절 |
| `deploy-checks.yml` | [52081287581](https://github.com/winterholic/Application-Intent-Protocol/actions/runs/52081287581) | success | job `tls-proxy` |
| `macos-platform-tests.yml` (1차) | [52081285020](https://github.com/winterholic/Application-Intent-Protocol/actions/runs/52081285020) | cancelled(인프라) | 15분 대기 뒤 `The job was not acquired by Runner of type hosted even after multiple attempts`, 어노테이션 `jobs targeting macOS arm64 runners may experience longer queue times`. 단계가 하나도 실행되지 않았으므로 코드 결과가 아니다 |
| `macos-platform-tests.yml` (재실행) | [52082983609](https://github.com/winterholic/Application-Intent-Protocol/actions/runs/52082983609) | success | SHA는 그 사이 main이 움직여 `2ee240c12256551d3f5dc670bddefa6f1c3ceabf`. job `macos-sandbox`: Seatbelt 프로필·sandbox 시험, v4_1(네트워크 차단 Node·Python worker), operation-only service, v6 worker lifetime·transport 4개 단계 모두 success |

`platform-matrix` job 단계(Intel, aarch64 Linux 모두 같은 단계): PostgreSQL 17 준비, `Build the service CLI for this target`, `Host facts`, `Platform matrix, dependency and sandbox checks`(5 tests pass), `Fresh install, upgrade by acknowledged digest, old-definition refusal and restore`, 고정 baseline 바이너리 빌드, `Engine upgrade drill`(스키마 업그레이드와 두 롤백) 전부 success. Host facts 원문 발췌:

- Intel: `Darwin ... RELEASE_X86_64 x86_64`, macOS 15.8.3(24H241), Node v26.15.1, `aip 1.0.0`. 이 runner의 `psql`은 18.6이고 서버는 job이 설치한 PostgreSQL 17이다.
- aarch64 Linux: `Linux ... aarch64 GNU/Linux`(7.0.0-1020-azure), Ubuntu GLIBC 2.39, `bubblewrap 0.9.0`, psql 17.12, `aip 1.0.0`. 이 빌드의 `objdump -T` 최댓값은 `GLIBC_2.39`다. runner(ubuntu-24.04)에서 만든 디버그 빌드이므로 INSTALL.md의 glibc 2.34 하한 표(release.yml의 bookworm 컨테이너 빌드)를 증명하지 않는다.

한계: 이번 run들은 `platform-matrix.json`이 Intel macOS·aarch64 Linux에 적은 증거 중 `ops-gaps.yml#platform-matrix`만 다시 돌렸다. `release.yml#build-cli`(아카이브 빌드, glibc 상한 검사)는 지시에 따라 실행하지 않았다. aarch64 Linux에서 Docker 이미지와 worker(Bubblewrap) 경로는 CI로 실행하지 않았다(`app-packages.yml`은 x64 runner). Intel macOS에서 worker sandbox(`macos-platform-tests.yml`)는 `macos-15`(arm64) 한 곳에서만 돈다.

### 3. 오프라인 wheel 빌드와 로컬 묶음으로 INSTALL.md 따라 하기

macOS arm64, Python 3.14.7, Node v26.9.0, 새 디렉터리 `fresh-install/`. 아카이브 URL(`TBD`)과 `gh attestation verify`는 Release가 없어 못 따랐다. 대신 같은 소스에서 로컬로 만든 묶음을 `scripts/package-cli-archive.sh`로 `aip-1.0.0-aarch64-apple-darwin.tar.gz`로 만들고(스크립트 안의 `--version`·`service check`·`dev-jwt` 확인 통과), "다운로드한 것"으로 복사해 이후를 문서대로 했다.

**wheel 빌드(두 오프라인 경로).** `HTTP_PROXY`/`HTTPS_PROXY`/`ALL_PROXY=http://127.0.0.1:9`(죽은 프록시), `PIP_RETRIES=0`으로 인덱스 접근을 막은 상태.

| 경로 | 명령 | 결과 |
|---|---|---|
| wheelhouse | `PYTHON=<build만 설치된 venv> scripts/build-python.sh --out <새 디렉터리> --wheelhouse <setuptools-84.2.1 wheel 하나뿐인 dir>` | `Successfully built application_intent_protocol_sdk-1.0.0.tar.gz and application_intent_protocol_sdk-1.0.0-py3-none-any.whl` |
| 격리 없음 | `PYTHON=<build와 setuptools 84.2.1 설치 venv> scripts/build-python.sh --out <새 디렉터리> --no-isolation` | 같은 두 산출물 |
| 음성 대조 | 같은 wheelhouse 경로에 빈 wheelhouse | `pip install ... build-requirements` 실패(`CalledProcessError`). 프록시가 죽은 상태에서 성공한 위 두 경로가 인덱스를 쓰지 않았다는 증거 |

두 wheel의 sha256은 서로 다르다(`411b5307...` vs `6dcfc48f...`). 원인은 확인하지 않았다(바이트 재현성은 이 작업의 범위 밖).

**설치 따라 하기.** `package.mjs --profile release --out <새 디렉터리>`가 `{"ok":true,...,"files":9,"manifest":"SHA256SUMS"}`를 냈다(release 빌드 3분 15초, 소스는 `git archive HEAD` 복사본).

| 단계 | 결과 |
|---|---|
| INSTALL.md "CLI": `shasum -a 256 -c SHA256SUMS --ignore-missing`, `tar -xzf`, `bin/aip --version` | `aip-1.0.0-aarch64-apple-darwin.tar.gz: OK`, `aip 1.0.0`. 아카이브 내용 `bin COMPATIBILITY.md config.example.json example.aip extensions INSTALL.md LICENSE README.md tools` (문서의 목록과 일치) |
| GETTING-STARTED 1~4(URI 형식 `postgres://postgres@127.0.0.1:55812/aip_demo`) | `check`·`init` 정상, 데이터 INSERT 2건, `principal bind` `{"affected":1,"ok":true}`, `gen`, `serve`는 `workers` 없음 경고(`WORKERS_REQUIRED`, 문서 서술과 같음) 뒤 `listening`. `/ready` `{"ok":true,"status":"ready"}`, `/read` `"rows":[{"checked":false,"id":"11","title":"First event"}]`, `/apply` `{"changed":["11"],"ok":true,...}` |
| 5 TS SDK: `npm install --offline --ignore-scripts <tgz>`, `TOKEN=... node app.ts` | `found 0 vulnerabilities`, `[ { checked: true, id: '11', title: 'First event' } ] { changed: [], ok: true, ... unchanged: [ '11' ] }`(앞선 curl이 이미 mark했으므로 문서가 "정상"이라 적은 결과) |
| 5 Python: 새 venv에 wheelhouse 빌드 wheel 설치 | `1.0.0 aip-protocol/1.0`, `call.py`가 `[{'checked': True, 'id': '11', 'title': 'First event'}]`, `{'changed': [], 'ok': True, ..., 'unchanged': ['11']}` |
| 정리 `DROP SCHEMA aip_demo CASCADE` | `DROP SCHEMA` |

### 4. 버전 일치(check-versions)

```
node scripts/check-versions.mjs --tag v1.0.0 --npm-tarball <package.mjs 묶음의 sdk/aip-sdk-1.0.0.tgz> \
  --wheel <wheelhouse 빌드 wheel> --sdist <같은 sdist>
{"ok":true,"version":"1.0.0","pythonVersion":"1.0.0","npm":"@aip/sdk","pypi":"application-intent-protocol-sdk","protocol":"aip-protocol/1.0","coreIr":"aip-core/0.11","tag":"v1.0.0"}   (exit 0)
```

`--no-isolation` wheel·sdist도 같은 결과(`"ok":true`). 풀린 아카이브의 `bin/aip --version`은 `aip 1.0.0`, Linux arm64 패키지의 `BUILD.json`은 `engine_version aip 1.0.0`, `Cargo.toml` workspace `version = "1.0.0"`. `check-versions.mjs`에는 CLI 바이너리 옵션이 없어 CLI는 `--version` 출력으로 따로 대조했다. `node --test product/tests/version-check.test.mjs product/tests/python-build-script.test.mjs`: `tests 18, pass 17, fail 0`(1개는 skip).

### 남은 일

- 아카이브 다운로드·`gh attestation verify`·SHA256SUMS 절차는 첫 Release 뒤에만 가능하다(로컬 묶음으로 대체했음을 위에 기록).
- `release.yml#build-cli`의 Linux 컨테이너 빌드와 glibc 2.34 상한, Intel/aarch64 아카이브 실행은 FINAL-18 RC에서(메인).
- aarch64 Linux에서 Docker 이미지·worker는 CI 미실행(로컬 OrbStack 한 번뿐).
