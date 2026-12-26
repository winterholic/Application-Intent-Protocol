# DX-08 시작 템플릿, 쿡북, 오래된 예제 탐지 결정

- 날짜: 2026-12-26 (창시자 승인: 권고 설계를 새 공개 계약으로 구현해도 된다)
- 범위: `product/templates/*`, `product/tools/templates.mjs`, `product/COOKBOOK.md`(생성), `tools/fresh-checkout-walkthrough.mjs`, 시험 `product/tests/templates.test.mjs`. 제품 DSL·wire·fingerprint는 바뀌지 않는다. 형제 저장소 `aip-starter`는 읽기만 했고 변경하지 않았다.

## 결정

1. **템플릿은 실행되는 앱이다.** 디렉터리 하나에 `app.aip`, `aip.app.json`, `seed.sql`, (필요하면) worker 모듈, `template.json`(제목, 요약, 기능 id, 문서 링크, 행위자, 시나리오 단계)을 둔다. 여섯 개: `private-notes`(read/create/apply/filter), `stock-ledger`(입력 있는 전이, 낙관적 동시성, 멱등 key 재생), `visit-counter`(upsert), `ranked-trades`(window), `order-compose`(compose 롤백), `order-extension`(Node 쓰기 확장과 db 보장).
2. **문서는 생성물이다.** 템플릿 README, `product/COOKBOOK.md`, `templates.lock.json`을 같은 입력에서 만든다. 손으로 쓴 설명이 코드와 어긋날 수 없다. 읽는 쪽이 복사하는 명령(check, manifest, gen, run)도 README 안에 생성돼 있다.
3. **오래된 예제는 세 겹으로 잡는다.** (a) 정적: 입력 해시와 실행 digest를 잠금 파일에 고정해, 의도 없는 변경과 재생성 누락을 `check`가 실패시킨다. (b) 링크: 문서 링크 대상과 기능 id를 파일 시스템과 `aip service catalog --public`의 레지스트리(DX-01)에 대조한다. (c) 동적: 단계를 실제 서버에 실행해, 컴파일은 되지만 의미가 달라진 정의(예: 재고 계산식 변경)를 잡는다. 시험은 각 경우를 변형한 사본으로 증명한다.
4. **fresh checkout은 새 clone으로 증명한다.** `tools/fresh-checkout-walkthrough.mjs`는 현재 저장소의 커밋된 HEAD를 새로 clone하고 README의 sh 블록 명령을 문자 그대로 실행한다. PATH에는 `aip`만 심볼릭 링크로 있다. 작업 트리에만 있는 파일이나 바뀐 경로를 잡는다. verify.sh의 Node 시험 목록(`product/tests/fresh-checkout.test.mjs`)에 들어 있어 CI가 검증 후보 커밋마다 실행한다.
5. **커버리지는 숨기지 않는다.** 쿡북은 기능 카탈로그 id 중 템플릿이 있는 것과 없는 것을 둘 다 적는다. 없는 것은 provider, 브로커, Mongo/Redis, 모델 엔드포인트 같은 외부 기반이 필요하거나 전용 통합 시험이 있는 기능이다.

## 기각한 대안

- README를 손으로 쓰고 시험이 일부 문구를 확인: 문장은 어긋나도 시험이 통과한다.
- 모든 기능 id에 템플릿: 외부 기반이 없는 일회용 PostgreSQL에서는 실제 실행으로 증명할 수 없는 기능(provider 등)을 예제로 만들면 거짓 증거가 된다.
- `aip-starter` 저장소에 템플릿 추가: 이 작업의 범위 밖이고 읽기 전용 조건이다.

## 한계(정직하게)

- "사람이 처음 보는 눈으로 따라 하기"는 이 환경에서 만들 수 없다. 새 clone 안에서 명령을 문자 그대로 실행하는 기계 실행과, 처음 보는 AI 에이전트가 README만 보고 수행하는 실험(증거 문서)으로 대신하며, 독립된 사람의 확인은 남은 일이다.
