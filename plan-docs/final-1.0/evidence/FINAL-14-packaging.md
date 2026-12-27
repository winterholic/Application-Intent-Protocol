# FINAL-14 패키징·설치·템플릿 검증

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
- `examples/*/app.aipoc`: README의 `aip check examples/ariari/app.aipoc`, `aip core ... --digest`가 실제로 동작(`0 error(s)`, `sha256:...`)하고, 네 예제는 `aip-cli`의 `golden`, `codes`, `conformance`, `core_ir` 시험이 읽는다(`cargo test -p aip-cli` 통과). 제품 경로 예제는 `product/templates/`와 `product/examples/`다.

## 미실행·한계

- Linux 미실행. 새 시험 3개(`doc-drift`, `adopt-existing-db`, `python-type-rejection`)는 `tools/verify.sh`에 있어 `verify.yml`(약 45분) 실행 때 Linux에서 돈다. 단독 workflow가 없어 따로 dispatch하지 않았다. 필요하면 메인이 `verify.yml`을 한 번 dispatch한다.
- `scripts/build-python.sh`의 오프라인 경로(`--wheelhouse`, `--no-isolation`)는 실행하지 않았다. wheel은 `python -m build`로 만들었다.
- `Intel macOS`, `Linux aarch64`, Docker 이미지(`DOCKER.md`)는 확인하지 않았다.
- 문서 안의 서술형 주장(수치, 날짜, "확인했다")은 자동 검사 대상이 아니다. 시험이 보는 것은 명령, flag, 링크, 앵커, 경로, 오류 코드다.
