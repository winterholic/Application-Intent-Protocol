# AIP (Application Intent Protocol)

> Describe your application once.

AIP는 애플리케이션의 데이터와 행위를 선언하고, 서버가 검증된 정의·권한·계약에 따라 실행하는 백엔드 프레임워크다. 백엔드 서버를 없애는 것이 아니라 기능마다 반복되는 Controller·DTO·Validation·Service·Repository·권한·트랜잭션·오류 처리·API 문서 작성을 공통 컴파일러와 런타임으로 옮긴다. 비즈니스 규칙을 정하고 바꾸는 책임은 개발자에게 있다.

> **1.0 상태: RELEASE_BLOCKED.** 1.0.0 출시 후보를 준비 중이며 정식 태그와 Release는 아직 없다. [현재 1.0 제품 표준](plan-docs/1.0-product-standard/README.md)과 [최종 출시 기준](plan-docs/1.0-product-standard/06-RELEASE-GATE.md)이 목표·수용 및 출시 판정의 정본이다. 과거 검증이나 개별 회귀 성공은 전체 후보 출시 승인을 뜻하지 않는다.
>
> 현재 지원표 판정은 지원 11, 조건부 8, 제외 0이다. 이는 제품 표준의 전체 완료율이나 출시 승인 수치가 아니다.

## 제품 경로와 지원 범위

- 정식 제품은 `aip service`다. `.aip` 파일에서 resource, expose, transition 등으로 필요한 데이터와 행위를 정의한 다음 검사·생성·초기화·변경배포·실행한다. 별도 화면마다 endpoint와 DTO를 추가하는 방식으로 되돌리지 않는다.
- 정식 지원은 PostgreSQL 17로 제한한다. MySQL·MariaDB 실험 및 조건부 경로는 1.0 배포 묶음의 지원 대상이 아니다. 지원 11, 조건부 8, 제외 0으로 판정한 [1.0 지원 범위](product/SUPPORT.md), 미지원 요구와 확장 경계는 [표현력 한계](product/LIMITS.md)를 따른다.
- tenant 자동 격리는 제품 PostgreSQL에서 운영자가 명시적으로 켠 경우에만 조건부 지원이다. 활성화하지 않은 배포의 조직 경계는 정의의 행 정책으로 작성한다. 적용 범위는 지원표 13번을 따른다.
- TypeScript·Python 생성 SDK는 선언된 계약과 wire를 사용한다. 원시 HTTP, 생성 binding, 선택적 helper 및 설치 SDK를 구분한다. 공개 registry 게시와 정식 지원 확대는 별도 승인 사항이다.
- Core `.aipoc` 명령은 역사적 실험 경로다. `aip service` 제품 문법 및 지원 판정과 합산하지 않는다.

## 시작하기

[설치 안내](product/INSTALL.md)에서 대상 플랫폼과 소스 기반 CLI/SDK 설치를 확인한다. 처음 사용한다면 [시작 가이드](product/GETTING-STARTED.md)에서 빈 디렉터리로 시작해 PostgreSQL에 정의를 배포하고 생성 SDK로 실제 읽기와 쓰기를 실행할 수 있다.

빌드 환경이 준비된 checkout에서 먼저 DB 없이 작성 흐름을 확인할 수 있다.

```sh
cargo build --locked -p aip-cli --bin aip
./target/debug/aip service check product/examples/calibration-authoring/app.aip
./target/debug/aip service catalog product/examples/calibration-authoring/app.aip --wire decimal
out=$(mktemp -d)
./target/debug/aip service gen product/examples/calibration-authoring/app.aip --wire decimal --lang ts --out "$out/binding.ts"
./target/debug/aip service gen product/examples/calibration-authoring/app.aip --wire decimal --lang python --out "$out/binding.py"
```

위 명령은 독립 정의를 검사하고 계약/생성물을 작성하는 오프라인 흐름이다. 서비스 기동·DB·권한·worker 실행을 검증한 것이 아니다. 설치 SDK와 실제 운영 절차는 아래 안내를 따른다.

| 독립 예제 | 무엇을 확인하는가 |
| --- | --- |
| [Calibration archive](product/examples/calibration-authoring/README.md) | 전이·조합·집계·확장·managed operation의 작성, 설명, 선택적 생성 도구. 오프라인 예제 |
| [Parcel packing](product/examples/parcel-authoring/README.md) | 동일 의도를 여러 작성 형식으로 표현, nullable 부분 변경과 조합 계약. 오프라인 예제 |
| [앱 패키지 예제](product/examples/README.md) | 독립 event check-in과 folder notes 앱 입력, 패키징·설치 절차 |
| [실행 쿡북](product/COOKBOOK.md) | 작은 일반 백엔드 기능의 정의·시드·시나리오. 실제 검증을 위한 별도 격리 PostgreSQL 필요 |

## 제품 문서

| 원하는 일 | 문서 |
| --- | --- |
| 기본 문법, 작성·설명, 기능 찾기 | [정의 문법](spec/definition-syntax.md), [개발자 작업 루프](product/DEVELOPER-WORKFLOW.md), [기능 카탈로그](product/FEATURE-CATALOG.md) |
| 일반 변경·조합·업무 전이, 제한과 확장 | [일반 갱신](product/GENERAL-UPDATE.md), [표현력 한계](product/LIMITS.md), [정의 한계](spec/definition-limits.md) |
| 사용자 앱에서 호출하기 | [설치 SDK와 사용법](product/SDK.md), [계약 호환 표](COMPATIBILITY.md), [변경 기록](CHANGELOG.md) |
| 실제 운영 설정·배포·변경 | [제품 서비스 운영](product/OPERATIONS.md), [운영 인증](crates/aip-auth/README.md), [마이그레이션](crates/aip-migrate/README.md), [외부 인프라](product/INFRASTRUCTURE.md), [관리 실행](product/MANAGED-EXECUTION.md) |
| 설치용 앱 묶음과 운영 환경 | [앱 패키지 설치·변경배포](product/APP-DEPLOY.md), [Docker·네이티브 서비스](product/DOCKER.md), [운영 대응](product/OPERATIONS-RUNBOOK.md) |
| 진단과 오류 | [정의 진단](spec/definition-diagnostics.md), [wire 오류 코드](spec/wire-errors.md), [클라이언트 오류 코드](spec/client-errors.md) |
| 검증·릴리스 준비 | [검증 절차](product/VALIDATION.md), [실행 증거](plan-docs/1.0-product-standard/evidence/), [제품 검증 기록](product/VERIFICATION.md), [릴리스 게이트 실행 절차](product/RELEASE-GATE.md), [1.0.0 릴리스 노트 초안](product/RELEASE-NOTES-1.0.0.md) |

## 개발 및 검증

제품 개발 방향은 [제품 비전](plan-docs/1.0-product-standard/01-PRODUCT-VISION.md), [목표 아키텍처](plan-docs/1.0-product-standard/02-TARGET-ARCHITECTURE.md), [기능 표준](plan-docs/1.0-product-standard/03-CAPABILITY-STANDARD.md)을 따른다. [103개 구현 체크리스트](plan-docs/1.0-product-standard/04-IMPLEMENTATION-CHECKLIST.md)가 현재 실행 단위와 수용 조건이고, [검증 표준](plan-docs/1.0-product-standard/05-VALIDATION-STANDARD.md)은 실제 증거·독립 비교의 조건이다. 상태와 의존성은 정본에서 가져오며 이전 계획의 완료 숫자로 대체하지 않는다.

[검증 절차](product/VALIDATION.md)에 따라 고정된 Rust/Node toolchain, 격리 테스트 환경 및 실제 fixture를 준비한다. 제품 엔진의 형식·경계·정의 및 SDK 검증을 수행하는 명령과 작업별 실제 PostgreSQL/Worker/provider 검증 범위가 구분되어 있다. 전체 RC는 정확한 후보 SHA의 필수 단계와 운영·설치·호환성·별도 승인까지 충족해야 한다.

기존 설계·PoC·실험 및 과거 결정은 역사적 기록으로 남아 있다. [설계 원칙](docs/PRINCIPLES.md), [결정 기록](docs/DECISIONS.md), [Core 문법](spec/grammar.md)과 [Core 진단 코드](spec/diagnostics.md)는 해당 맥락을 설명하며 제품 경로의 현재 지원을 주장하지 않는다. Core 런타임 명령은 `--features poc-runtime` 별도 빌드에서만 실행한다. 기존 검증 결과는 해당 SHA와 시험 범위로만 재사용한다.

## 라이선스

MIT. [LICENSE](LICENSE)를 따른다.
