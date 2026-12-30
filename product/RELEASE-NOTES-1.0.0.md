# AIP 1.0.0 릴리스 노트 (초안)

**초안이다. 소유자 승인 전이며 태그, GitHub Release, registry publish는 아직 없다.** 확정되지 않은 항목은 `TBD`로 적었다. 이 노트는 `release.yml`이 만드는 GitHub Release 초안의 본문으로 쓴다.

릴리스 날짜: TBD. 태그: `v1.0.0`(TBD).

## 요약

AIP(Application Intent Protocol) 1.0.0은 정의 파일 하나로 인증·정책·트랜잭션을 갖춘 서비스를 PostgreSQL 위에 띄우는 엔진(`aip` CLI)과 두 호출 SDK(TypeScript, Python)의 첫 안정 릴리스다. Core, TypeScript SDK, Python SDK는 같은 버전 1.0.0을 쓴다(lockstep).

## 구성과 버전

| 구성 | 값 |
| --- | --- |
| 엔진(`aip --version`) | `aip 1.0.0` |
| TypeScript SDK | `@aip/sdk@1.0.0`(이름 잠정, 소유자 승인 대상) |
| Python SDK | `application-intent-protocol-sdk==1.0.0`, import 이름 `aip_sdk`(이름 잠정, 소유자 승인 대상) |
| wire protocol | `aip-protocol/1.0` |
| Core IR | `aip-core/0.11`(1.0에서 올리지 않음, 이유는 [COMPATIBILITY](../COMPATIBILITY.md)) |

## 변경점

- **버전 원천 통일.** 루트 `Cargo.toml`의 workspace 버전 하나가 엔진, TypeScript SDK, Python SDK, 패키징 도구, smoke의 버전을 정한다. 어긋나면 `scripts/check-versions.mjs`가 실패한다.
- **protocol `aip-protocol/0.1` → `aip-protocol/1.0`.** 계약 문서의 `protocol` 필드와 생성 binding 헤더 주석이 바뀐다. 계약 지문은 바뀌지 않는다. 호환 경계는 protocol의 major다. 1.x 안에서는 계약 문서에 선택 필드를 더하는 변경만 있다.
- **패키지를 publish할 수 있게 정비.** TypeScript tarball은 더 이상 `private`이 아니고 `license`, `repository`, `files`, README, LICENSE를 갖췄으며 내부 `spikes/` 경로가 없다. Python wheel과 sdist에는 LICENSE와 README(long description)가 들어간다.
- **패키지 이름을 한 곳에서 정한다.** `product/release.config.json`. 기본값은 npm `@aip/sdk`, PyPI `application-intent-protocol-sdk`다.
- **제품 바이너리 빌드가 `PG*` 환경 변수에 막히지 않는다.** `aip-test-support`의 `build.rs`는 테스트 빌드에서만 `PG*` 변수를 거부하고, 테스트 DSN을 꺼내는 시점에도 같은 검사를 한다. 개발자 셸에 `PGHOST`가 있어도 `cargo build -p aip-cli`가 성공한다.
- **release 빌드가 테스트 안전장치와 분리됐다.** `aip-test-support`가 `aip-cli`의 release 의존 그래프에 없다(`spike-v2-read`와 `spike-v6-transport`의 `test-db` feature 뒤로 이동). `cargo tree -p aip-cli -e normal,build -i aip-test-support`가 비어 있고, 테스트 빌드의 `PG*` 거부는 그대로다.
- **개발용 토큰 도구 동봉.** 릴리스 아카이브와 `package.mjs` 묶음에 `tools/dev-jwt.mjs`가 들어 있어 저장소 checkout 없이 개발 토큰을 만든다(운영 금지). 앱 패키지에는 넣지 않는다.
- **앱 패키징 검사 강화.** 정의가 worker 확장을 선언했는데 manifest에 `extensions`가 없거나 모듈 파일이 없으면 `package.mjs --manifest`가 실패한다. `config.example.json`에는 `workers` 블록 예시가 들어간다.
- **배포 실패 원인 분류.** `app-deploy`의 `SERVICE_FAILED`가 `cause`(`DB_UNREACHABLE`, `SCHEMA_EXISTS`, `DB_PRIVILEGE`, `PLAN_DIGEST_MISMATCH` 등)와 `engineCode`를 알려 준다. 엔진 원문은 계속 전달하지 않는다. 엔진의 `init`은 이미 있는 schema를 `SCHEMA_EXISTS`로 보고한다(이전에는 `DB_INIT`).
- **SDK 버전 식별.** 두 SDK가 자기 버전을 노출하고 `x-aip-sdk` 헤더로 보낸다. 서버는 로그와 진단에만 쓰고 거부하지 않는다. 브라우저에서 SDK 1.0.0을 쓰려면 엔진도 1.0.0 이상이어야 한다(CORS 허용 헤더). 자세한 내용은 [COMPATIBILITY](../COMPATIBILITY.md#sdk-버전-식별).
- **Python wheel을 오프라인으로 빌드할 수 있다.** `scripts/build-python.sh --wheelhouse|--no-isolation`. 요구사항은 [INSTALL](INSTALL.md)에 있다.
- **릴리스 자동화.** 태그 push로 시작하는 `release.yml`: 4개 플랫폼 CLI 아카이브, `SHA256SUMS`, 빌드 provenance attestation, GitHub Release 초안, npm provenance publish, PyPI trusted publishing. 승인(environment `release`)과 태그 조건 없이는 publish하지 않는다.
- **Linux 바이너리의 glibc 하한을 낮췄다.** Debian 12(glibc 2.36) 이미지에서 빌드해 요구 glibc가 2.39에서 2.34로 내려갔다(aarch64 측정). 자세한 내용은 [INSTALL](INSTALL.md#glibc-하한).

### 표현력 변경 (기준 `4e132564`..`be94d064`)

서버 코드 없이 선언만으로 쓸 수 있는 쓰기를 넓혔다. 모두 PostgreSQL 전용이고 새 정의에서만 쓰인다. 기존 정의의 facts, 계약 지문, 실행 digest, 생성 binding은 바뀌지 않는다(저장소 정의 46개와 63개를 기준 binary와 비교). 호환 경계는 [COMPATIBILITY](../COMPATIBILITY.md#표현력-변경의-호환-경계), 사용법은 [일반·부분 수정](GENERAL-UPDATE.md), [SDK](SDK.md#묶음bundle과-조합compose), [표현력 한계](LIMITS.md)다.

- **결과 참조.** 한 `bundle`에서 앞 create가 만든 행의 ID를 뒤 create의 참조 필드(`refs`)나 뒤 전이의 대상(`target.created`)으로 넘긴다. TypeScript는 `client.bundle(b => ...)` 빌더와 `Created<R>` 핸들, Python은 `aip_sdk.created(i)`다. 주문과 줄을 한 요청에 만들고 중간에 실패하면 고아 행이 남지 않는다(`600b86ad`, `12421f9d`).
- **제한 산술.** 전이의 `input { … }`와 `to f = f ± 항`(Int·Decimal, 항은 하나이고 양수). 서버가 잠근 행에서 계산하고 범위를 벗어나거나 NULL이면 `WIRE.BAD_VALUE`로 전체를 롤백한다. 곱셈, 두 항 이상, `repeat unchanged`와의 조합은 없다(`acaed2ab`, `b1bda3b2`, `e76efbab`).
- **bundle 안 compose.** `atomic[]`에 `{"compose","targets","steps"}`를 넣어 compose와 apply·create를 한 트랜잭션에 묶는다. 중첩은 없고 `refs`는 compose 연산을 가리킬 수 없다. compose가 든 묶음의 응답에만 `ops` 구간이 붙고 compose 없는 묶음의 응답은 이전과 같다(`a947289e`, `583c4e07`).
- **쓰기 확장의 `ctx.data.create`.** `access create.<Resource>`로 호출자의 공개 create 경로를 통해 한 행을 만든다. `ctx.data.apply`는 `input`을 받는다. Node `ctx.d.ts`와 Python `aip_ctx.py` 타입 파일은 저장소 소스에 있고 SDK 패키지에는 포함되지 않는다(`27f87d10`, `c24bede4`, `3a6edf5f`).
- **Decimal `sum`.** `release sum(f)`가 `Decimal(p,s)`를 받는다. 결과는 `Decimal(p',s)` JSON 문자열(`"50.70"`, 빈 집합 `"0.00"`)이고 `rows read`를 적용한다. 합이 p'를 넘으면 `WIRE.OUTPUT_INVALID`다(`79f2d3e8`). 이후 main에 행별 `avg`, `countDistinct`, 두 필드 곱의 합 `sumProduct`가 더해졌다([LIMITS](LIMITS.md), [지원 범위](SUPPORT.md) 4번).
- **정책 작성 경고 3종.** `DEF.ADVISORY_TENANT_UNSCOPED_READ`, `DEF.ADVISORY_PUBLIC_READ_TENANT_FIELD`, `DEF.ADVISORY_WRITE_WIDER_THAN_READ`. 조언만 하며 정의를 거부하지 않고 `--dev-checks` 없이도 나온다. 저장소 정의 63개 중 2개에서 3건이 새로 나왔다(FlaskBB `Message` create, FaceReview `Video`·`Comment` create). 경고를 실패로 취급하는 CI가 있으면 영향을 받는다(`79f2d3e8`).
- **진단 JSON 고정.** `aip service check`의 성공(stdout, 종료 0)과 실패(stderr, 종료 1) JSON의 키 집합과 타입을 시험으로 고정했고 항목에 `severity`(`warning`, `error`)가 더해졌다(`7e367ead`).
- **완료된 멱등 응답 재생.** PostgreSQL 쓰기 확장의 같은 key 재전송이 이미 커밋된 결과를 worker 슬롯 없이 `replayed: true`로 돌려준다. 이전에는 슬롯이 차면 `WIRE.WORKER_BUSY`였다. 진행 중인 key는 기존 경로를 따른다(`241ae37f`, `7cdfed93`).
- **암호화 리소스 거절.** `ctx.data.create`는 암호화 필드가 있는 resource를, 암호화가 켜진 서버는 묶음 안 compose·`refs`를 `WIRE.UNSUPPORTED`로 거절한다. 저장 필드 암호화는 PostgreSQL 관리형 경로에서만 조건부로 지원하고 MySQL 서빙은 시작을 거절한다([지원 범위](SUPPORT.md) "PostgreSQL 17 한정")(`3a6edf5f`, `dc68e4e6`).
- **행 잠금 모드 조정.** 키를 바꾸지 않는 전이는 `FOR NO KEY UPDATE`, 키 변경·삭제·자식 행 갱신·삭제 효과는 `FOR UPDATE`다. 주문 줄을 먼저 만드는 묶음과 재고 차감 묶음이 동시에 올 때의 교착을 없앴고 응답 값은 같다(`824cc0e1`, `dc68e4e6`).
- **`DEF.ACCESS_MISMATCH` 문구 정정.** 같은 정의를 같은 코드로 거부하고 실제 틀린 이유를 문구로 알려 준다(`79f2d3e8`).

### 1.0 최종 고도화 (기준 `c65ed60f` 이후, FINAL-01..17)

계약과 기존 wire를 깨지 않는 추가와 결함 수정이다. 각 항목의 재현, 실행 명령, 한계는 [`plan-docs/final-1.0/evidence/`](../plan-docs/final-1.0/evidence/)에 있다. 이 목록은 1.0 범위 안의 작업 결과이며 출시 승인이 아니다.

- **언어 독립 계약 지문(선택).** `/capabilities`에 선택 필드 `canonicalContractFingerprint`가 더해졌고 `aip service catalog --canonical`, `aip service diff --canonical`이 같은 값을 낸다. 기존 `contractFingerprint`, `x-aip-contract`, 생성 binding의 지문 값과 계산식은 1.x 동안 바뀌지 않는다. 새 필드는 비교 도구용이며 SDK는 무시한다(FINAL-01).
- **wire 오류 코드 1.0 집합 고정.** 코드를 지우거나 class·retry를 바꾸면 시험이 실패한다. TypeScript와 Python SDK가 실패한 쓰기를 같은 방식으로 분류하는지, job 엔진이 스스로 재시도하는 코드가 레지스트리에서 `later`인지 대조한다(FINAL-02, `wire-error-retry-parity`).
- **생성 Python 타입.** 읽기 질의·결과·관계, 쓰기·upsert 입력과 결과, job 타입이 생성되고 `mypy --strict`를 통과한다. 생성 `read_*`는 TypeScript처럼 돌려받은 행을 검사한다. 알려진 제한: TypeScript create 타입은 `Time`·`Url` 필드를 `never`로 만든다([SDK](SDK.md)). 표현을 바꾸면 정의 6개의 지문이 바뀌어 1.0에서는 고치지 않았다(FINAL-02, FINAL-10).
- **배포 전 사전 검사 `aip service preflight`.** 정의와 설정을 함께 보고 기능별 선언·빌드 포함·어댑터·필요 설정·지원 행·해결 방향을 `aip-preflight/1` JSON으로 낸다. 막는 문제가 있으면 종료 코드 1이다. `--live`는 PostgreSQL에서만 DB를 읽는다. `serve`는 job·worker 구현을 선언했는데 `workers`가 없으면 listening 뒤에 stderr `startup_warning`(`WORKERS_REQUIRED`) 한 줄을 남긴다(FINAL-04).
- **우아한 종료.** 종료 신호를 받으면 `/ready`가 503 `{"ok":false,"status":"draining"}`이 되고(`/health`는 200) 새 연결과 새 job claim을 멈춘 뒤, 진행 중인 요청과 job이 `limits.shutdown_grace_ms`(기본 15000, 0이면 즉시 중단, 최대 300000) 안에 끝나기를 기다린다. 넘기면 중단하고 job은 lease가 끝난 뒤 다른 인스턴스가 이어받는다. 외부 효과의 exactly-once는 약속하지 않는다. 이전에는 종료 신호에서 진행 중인 요청과 worker를 바로 중단했다([OPERATIONS](OPERATIONS.md), FINAL-06).
- **요청 시간 예산.** DB 연결 준비의 tenant 설정 왕복을 요청 deadline 안으로 옮겼다. DB가 끊기면 `/ready`는 unready, `/health`는 live이며 `WIRE.DB_UNAVAILABLE`로 답하고 재시작 없이 회복한다. 아직 job 경로, stream 준비, object transport, MySQL 관계 adapter의 독립 timeout 감사는 끝나지 않았다(FINAL-07).
- **확장 ABI 문서와 fail closed.** [EXTENSION-ABI](EXTENSION-ABI.md)가 안정 표면 14개, 실험적(`stream`, `model`, `webhooks`, `mongo`, `redis`, `actor`)과 내부 표면을 가르고 ABI 1을 두 번의 minor 릴리스와 6개월 중 긴 기간 동안 받는다고 적는다. 서버는 모르는 worker frame을 받으면 worker를 폐기하고 `WIRE.WORKER_FAILED`로 끝낸다(이전에는 조용히 건너뛰었다). 새 설정 `limits.write_calls`는 쓰기 확장의 `ctx` 호출 상한을 올린다(기본 20, 최대 200, 초과는 `WIRE.CALL_LIMIT`). 실험적 `ctx.actor`는 검증된 호출자 id를 읽기 전용으로 준다(FINAL-13, FINAL-16).
- **이행 시나리오와 사전 계획.** 이행 시나리오 5개를 실제 PostgreSQL 17과 공식 CLI로 고정했고 지원·거부 범위는 [OPERATIONS](OPERATIONS.md)에 있다. `aip service preflight --live`는 `migrate`와 같은 digest의 계획을 읽기 전용으로 보여 주고 Int 범위 밖의 기존 행을 경고한다. 한계: Int·Decimal 범위 추가는 기존 행을 소급해 막지 않고, 롤백은 백업 복원이며, 대형 테이블의 무중단 변경은 범위 밖이다(FINAL-08).
- **권한 불변 조건 시험.** 실행 경로 10개 × 시나리오 4개 표로 회귀를 채웠다. 이벤트·파일 접근은 안정적인 owner와 현재 유효한 principal 인증 기준이다. 폐기된 토큰은 거절하고 동일 주체·actor의 유효한 재바인드는 owner를 유지한다. 구독 단위 ACL은 1.0 밖이다. Socket.IO는 권한이 바뀐 뒤 다음 프레임에서 거절·종료하고 능동 종료는 없다(FINAL-05).
- **문서와 CLI의 일치 시험.** 문서의 명령·flag·링크·경로·코드 예제가 실제 binary와 어긋나면 시험이 실패한다(`doc-drift`). 기존 DB 채택 안내와 템플릿 6개의 버전 일치도 시험한다(FINAL-14).
- **결함 수정.** MySQL listener가 workers 없이 `gen`과 다른 지문을 광고하던 것(MySQL은 출시 묶음에 없다), MySQL manifest scope, 배포 facts 8곳의 digest 검증, 서버·preflight가 따로 가지던 기반 시설 검증이 어긋나 있던 것을 고쳤다(FINAL-03, FINAL-11).

## 설치

[INSTALL](INSTALL.md)을 따른다. 요약:

```sh
# CLI: GitHub Release 아카이브 (TBD: 공개 후 URL)
npm install @aip/sdk                                  # TBD: 이름 승인 후
pip install application-intent-protocol-sdk           # TBD: 이름 승인 후
```

`cargo install aip-cli`와 `pip install aip-sdk`는 제3자 패키지를 설치하므로 쓰지 않는다.

## 지원 플랫폼

| target | 상태 |
| --- | --- |
| `x86_64-unknown-linux-gnu` | glibc 2.34 이상. 첫 CI 실행에서 확인(TBD) |
| `aarch64-unknown-linux-gnu` | glibc 2.34 이상 |
| `aarch64-apple-darwin` | macOS 11 이상 |
| `x86_64-apple-darwin` | TBD. Intel runner 제공에 의존 |

CI가 네 target 모두에서 증명하는 것은 빌드, `aip --version`, `service check`다. PostgreSQL 전체 회귀와 worker 격리는 Linux x86_64 CI와 소유자 Mac의 수동 실행이 증명한다. Windows는 지원하지 않는다.

## 알려진 한계와 미정 항목

- **패키지 이름 확정**: npm scope와 PyPI 이름은 소유자 승인 전이다(TBD).
- **protocol 비교는 경고뿐**: 엔진이 `/capabilities`에 `protocol`을 싣고 Python SDK가 major 불일치를 `AipProtocolWarning`으로 알린다. 호출을 막지는 않는다(호환 판단은 계약 지문). TypeScript 클라이언트는 `/capabilities`를 부르지 않아 자동 경고가 없고 `protocolWarning()` 함수만 공개한다(자동 경고는 TBD).
- **Core IR 태그 `aip-core/0.11` 유지**: 배포 저널에 저장되는 값이라 올리지 않았다. IR 의미가 바뀔 때 올린다.
- **공개 Docker 이미지 없음**: 앱 패키지를 받아 직접 빌드한다.
- **릴리스 gate의 baseline**: 업그레이드·롤백 경로의 기준을 "직전 릴리스 태그"로 바꾸는 일은 첫 릴리스 뒤에 한다(TBD).
- **Intel macOS 지원**: runner 제공이 끊기면 제외한다(TBD).
- **SBOM attestation**: 1.0.1 이후에 검토한다(TBD).
- **표현력 변경은 PostgreSQL 전용이다.** MySQL 쓰기는 `input`·제한 산술을 `WIRE.UNSUPPORTED`로, 묶음의 `refs`·`target.created`·`compose`를 `WIRE.UNKNOWN_KEY`로 거절하고, **MySQL 읽기는 Decimal `sum`을 `WIRE.UNSUPPORTED`로 거절한다.** MySQL은 1.0 출시 묶음에 없다.
- **구서버는 새 요청 키를 거절한다.** `refs`, `target.created`, `input`, 묶음의 `compose`는 구서버에서 `WIRE.UNKNOWN_KEY`다. 새 문법을 쓰려면 서버와 SDK가 같은 릴리스여야 한다.
- **여전히 선언만으로 못 하는 것.** 관계 필터·정렬은 PostgreSQL 루트 read의 제한된 to-one scalar 경로와 to-many 가시 자식 eq/sameChild에 한정되고, 일반 중첩·all·negation 관계 조건, 다중 `groupKey`, 확장 입력의 일반 배열은 없다. nullable 정렬의 cursor는 `cursor; nullableCursor`를 선언한 읽기에서만 된다. 공개 `count`는 이제 원본 `rows read`를 적용하고 숨은 행까지 세려면 `release count public`을 명시한다(경고 `DEF.ADVISORY_PUBLIC_COUNT`). 기존 정의가 숨은 행까지 세던 값은 이행 때 달라진다. [표현력 한계](LIMITS.md)와 [지원 범위](SUPPORT.md)가 기준이다.
- **정책 작성 경고는 조언이다.** `exists` 정책, 이름이 다른 테넌트 필드, 테넌트 조건을 모든 정책에서 한꺼번에 뺀 정의는 놓치고, allow와 `rows read`가 같은 뜻을 다르게 쓰면 오탐할 수 있다. 자동 tenant 격리는 여전히 1.0 제외다.
- **진단 JSON 고정의 약속 수준.** 시험으로 키 집합을 고정했을 뿐 호환 약속(제거·타입 변경 금지)으로 문서화할지는 소유자 결정 전이다(TBD).

## 검증

릴리스 gate와 이전 릴리스 업그레이드·롤백 증거는 [RELEASE-GATE](RELEASE-GATE.md)에 있다. 이번 패키징 변경의 검증 결과(로컬 명령과 PR 검사)는 PR 본문에 있다. 산출물 해시는 Release의 `SHA256SUMS`와 `aip-1.0.0-manifest.json`(TBD)에 있다. 현재 필수 목록으로 후보 SHA에서 `release-candidate.yml`이 성공한 기록은 아직 없다(마지막 성공은 2026-11-22 `1eda239c`로 당시의 짧은 목록 기준이고, 12월의 `release/**` push 실행은 모두 실패했다). 필수 workflow와 job의 목록은 [FINAL-18 RC 준비](../plan-docs/final-1.0/evidence/FINAL-18-rc-prep.md)에 있다.

## 업그레이드

0.1.0에서 올릴 때 바뀌는 점: 생성 binding의 헤더 주석(`aip-protocol/1.0`), 앱 패키지 안의 SDK 파일 이름(`aip-sdk-1.0.0.tgz`), Python 배포 이름(`aip-sdk` → `application-intent-protocol-sdk`, 0.1.0은 공개된 적이 없다). 계약 지문은 바뀌지 않고, Core IR 태그를 유지했으므로 배포 저널에 기록된 IR digest도 같다. 기존 배포가 "변경됨"으로 읽히지 않는다는 점은 `upgrade-drill`이 확인한다. 이 시험은 릴리스 gate의 단계이며 마지막 전체 통과 기록은 [RELEASE-GATE](RELEASE-GATE.md)에 SHA와 함께 있다. 후보 SHA에서의 재실행 결과가 나오기 전에는 이 항목을 통과로 읽지 않는다.

새 binary로 기존 정의를 `aip service check`하면 정책 작성 경고가 새로 나올 수 있다(오류가 아니고 facts·지문·digest는 같다). `DEF.ACCESS_MISMATCH`와 compose 진단은 코드가 같고 문구만 다르다. 서버에 새 문법을 쓰는 정의를 배포하기 전에 구 listener와 구 SDK를 같은 릴리스로 올린다.
