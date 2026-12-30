# CLEAN-01 / CLEAN-02 / ARCH-01 — 초기 inventory와 전환 경계

기준 SHA: 5206910781c193a9772c6d438e0bfb54bc3f5286. GitHub recursive tree는 truncated=false. 총 tracked blob 3,917개. 창시자가 지정한 앱/포팅 및 관련 프로젝트의 명칭을 포함한 경로의 1차 탐색은 748개(12,978,180 bytes). 아래는 경로 기반 후보이며 본문 참조·별칭·의존성의 완전한 목록이나 제거 승인 목록이 아니다. 개인 이름 및 원본 내용은 여기서 다시 기록하지 않는다.

| 영역 | 후보 수 | 정제 경계 |
| --- | ---: | --- |
| porting | 599 | 앱 구현·포팅 oracle; 대체 검증 후 제품 tree 제거 |
| product | 81 | 앱 특화 fixture, browser·SDK·DB 시험; 기술 assertion 추출 후 독립 fixture |
| plan-docs | 28 | 앱별 연구·참조; 일반화된 증거 및 이력 ID만 유지 |
| crates | 15 | Rust integration, golden, migration; Cargo test target·공유 helper 연결 확인 |
| tools | 17 | 특정 oracle·실행 스크립트; 범용 도구와 구분 |
| conformance | 2 | 기존 sema 사례; 독립 언어 부정·정상 fixture 대체 |
| examples | 2 | 개인 앱 예제; 범용 예제 및 골든 대체 |
| .github | 2 | 앱별 수동 workflow; RC required graph 및 replacement 검증 선행 |
| docs | 1 | 설계 내 프로젝트 참조 |
| scripts | 1 | 앱별 실행 suite |

## 실행 가능한 검사 도구

`tools/repository_inventory.py`는 Git commit의 전체 tracked path와 UTF-8 blob을 읽고 literal 대소문자 무시 검색을 한다. 원본 본문과 검색어 자체는 출력하지 않는다. 로컬 uncommitted 파일을 읽지 않는다. 사용자의 앱 이름, 별칭, 내부 참조 문자열 목록을 **저장소 밖의 로컬 파일**로 유지한다.

~~~sh
python3 tools/repository_inventory.py --ref HEAD --terms-file /path/to/local-terms.txt > /path/to/local-inventory.json
python3 -m unittest discover -s tools -p test_repository_inventory.py
python3 tools/repository_inventory.py --ref HEAD --terms-file /path/to/local-terms.txt --require-clean
~~~

--require-clean은 일치가 있거나 검사하지 못한 내용이 하나라도 있으면 실패한다. 바이너리·비UTF8·크기 상한·submodule은 skipped 목록에 남기고 사람이 별도 검사해야 한다. 경로 자체는 보고서에 포함되므로 로컬 inventory를 그대로 공개 커밋하지 않는다. 검색어를 입력하지 않으면 오류로 종료한다. 이 도구는 보안 비밀 검출기나 의미적 유사성 검사기가 아니며, 문자열 목록에서 빠진 별칭이나 프로젝트 코드를 자동으로 식별하지 못한다. 초기 748개 수치는 위 도구의 실제 실행 결과가 아니라 GitHub tree의 경로 검색 결과다.

## 기존 시험 의미 보존: 1차 분해

기존 개인 앱 PoC E2E는 실제 PostgreSQL에서 다음 불변조건들을 검증한다. 독립 도메인 설계 시 앱 구현·모델·업무 명칭을 복제하지 말고 조건만 사용한다.

| 기술 불변조건 | 대체 설계 방향 | 연결 |
| --- | --- | --- |
| idempotent replay, 다른 payload에 key 재사용 거부, 무인증 거부 | 독립 자원 예약 또는 발급 요청의 replay/충돌 | DATA-06, SEC-01 |
| 필수 필드 검증, 상태 전이 거부, 숨은 행 비노출 | 작은 독립 상태 모델과 복수 주체 | BIZ-03, SEC-01 |
| 중첩 기간 배제, 동시 요청 중 하나만 성공 | 독립 시간 슬롯·배타 자원 경합 | BIZ-04, DATA-06 |
| owner 유일성, 역할 위임, 삭제 후 invariant repair | 독립 관리 대상의 책임자 변경 | SEC-02, FLOW-02 |
| commit 후 이벤트 및 알림, 중복 효과 억제 | 업무 상태 전이와 지속 알림 | RT-04, JOB-02 |
| 제한된 최대 수량, 동시 갱신 충돌 | 자원 quota 및 version 충돌 | DATA-06, SEC-03 |
| 개인 필드 암호화, 삭제 cascade, 작성자/관계 정책 | 독립 개인정보·관계 fixture | SEC-04, DATA-05 |

위 표는 읽은 E2E 소스의 초기 의미 분해다. 전체 assertion 목록이 아니고 새 fixture가 이미 존재한다는 뜻도 아니다. 다른 앱의 MySQL adoption, 외부 provider 및 브라우저 테스트 역시 각 독립 증거로 분해해야 한다. 제품 `aip service`의 검증과 PoC 기능 보존의 요구를 구분하고 후자의 제거는 별도 공개 계약 결정과 연결한다.

## Spike 정식화: 실제 직접 의존 확인

현재 `crates/aip-service/Cargo.toml`과 root workspace를 확인했다. 다음 7개는 workspace exclude에 있지만 제품의 직접 normal dependency다.

| 현재 모듈 | 제품 책임 | 다음 분석 |
| --- | --- | --- |
| v1-fixture | 정의 parsing/facts/digest | PoC syntax/sema 및 canonical contract 중복 |
| v2-read | read planning / IdWire | planner·adapter 정책의 소유권 |
| v3-write | transition planning | transaction·effects 책임 경계 |
| v4-worker | worker capability/실행 | aip-execution 및 runtime 경계 |
| v5-sdk | fingerprint·catalog·SDK 생성 | aip-contract 및 양 언어 SDK 정본 |
| v6-transport | HTTP·auth 연결·durable 실행 | transport와 실행 orchestration 경계 |
| v11-dev-checks | 개발 조언 | 필수 안전검사와 선택적 진단 분리 |

`aip-cli`는 PoC compiler crates를 기본 빌드에서 직접 의존하고 PoC runtime만 feature optional이다. `spike-0-ts`는 Rust release graph에 없지만 SDK build 도구 경로에 쓰인다는 기존 증거가 있다. 따라서 Rust graph에 없다고 삭제할 수 없다.

[FINAL-03](../../final-1.0/evidence/FINAL-03-architecture.md)의 adapter·deployed facts·preflight·job 판정 통합을 다시 구현하지 않는다. 최신 cargo tree/feature closure, TS/Python import closure, release source manifest, CI 명령을 실제 환경에서 다시 확인한다. 이 기록은 manifest와 기존 보고서를 읽은 정적 조사이며 cargo tree 재실행은 아니다.

## 상태 및 다음 실행

- CLEAN-01: IN_PROGRESS — tree path 후보 및 범용 검사 도구. 전체 본문·별칭·바이너리 검사는 남음.
- CLEAN-02: IN_PROGRESS — 초기 불변조건 분해. 기존 assertion 전수 대응, 독립 fixture 구현 및 회귀 필요.
- ARCH-01: IN_PROGRESS — 직접 의존 확인, 실제 transitive graph와 packaging closure 남음.
- RC-01 / PHI-03: IN_PROGRESS — [126개 대응표](RC-01-crosswalk.md) 작성, 세부 acceptance와 독립 리뷰 남음.

이 단계에서 테스트, 기존 workflow, 포팅 코드, 제품 dependency는 삭제하지 않았다. 특히 서로 다른 agent가 동일 파일을 동시에 정제하지 않도록 inventory/fixture/architecture의 소유 경계를 분리한다.

## 도구 자체 검증 (2026-12-28)

Python unittest 4개를 임시 Git repository에서 실행: 4 passed (0.240s). 경로/본문 일치, immutable commit, 원문 미출력, 바이너리·비UTF8·크기 상한의 미검사 처리, literal 검색, 종료 코드, Unicode/줄바꿈 경로를 검증했다. 실행한 두 파일의 Git blob SHA를 대조했다: `6d2565625558edaddbea9f71e93e4a285c1d6132` / `49c1cb4d302eefab229eaadaec817546caa4fa15`. 실제 AIP 전체 clone의 본문 스캔, Rust 빌드 및 DB/RC 검증은 이 환경의 원격 checkout 제한 때문에 수행하지 않았다. 기존 tree 기반 후보 수를 본문 전수 조사 결과로 해석하지 않는다.

동시 main 변경 `5968c1254e943bf97ab95b3ac540fb19a57ed1dd`의 수용 의존성 지도와 검증·release 보강을 보존하고 상태 행과 증거 링크만 병합했다.
