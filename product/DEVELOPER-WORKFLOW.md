# 개발자 및 AI 에이전트 작업 루프

현재 제품 CLI의 local author tooling 사용 예시. 새 서버 기능이나 배포 허용을 뜻하지 않는다. `aip --version --verbose`로 build SHA를 확인하고 [INSTALL](INSTALL.md)의 방법으로 같은 revision의 CLI와 SDK를 준비한다.

## 작은 피드백 사이클

아래는 저장소 루트에서 실행할 명령이다. 원본 정의를 변경하지 않는 확인부터 실행한다.

```sh
aip --version --verbose
aip service check product/tests/fixtures/facereview-mysql/facereview.aip
aip service catalog product/tests/fixtures/facereview-mysql/facereview.aip --wire decimal
aip service explain-operation product/tests/fixtures/facereview-mysql/facereview.aip --name rebuildRecommendationPool --wire decimal
```

`catalog`는 local-definition의 공개 read/apply/create/compose/aggregate/extension/operation 범위를 보여 준다. `readDescriptors`는 TypeScript 생성기와 같은 projector에서 가져온다. `contractFingerprint`와 `readOnlyContractFingerprint`는 서로 다른 binding scope다. 로컬 결과는 로그인한 호출자의 권한이나 실제 배포 상태를 증명하지 않는다. 실행 시 /capabilities와 고정 지문을 비교한다.

`explain-operation`은 declared operation의 입력/출력 descriptor, 수명, 효과, 의존성, 기한과 durable key 요구 여부를 표시한다. 요청 입력을 검증하거나 worker를 실행하지 않는다. DB 연결, 인가, 비용 측정도 하지 않는다. `explain-read`는 가상의 actor/clock을 명시하여 읽기 계획을 만든다. SQL은 별도 `--sql`로 요청할 때만 표시하고 bound parameter 값은 출력하지 않는다. 둘 다 실제 실행의 성공 또는 인가를 뜻하지 않는다.

생성 계약은 출력 경로를 분리해서 생성한다(기존 파일은 교체될 수 있으므로 작업용 디렉터리를 선택한다).

```sh
mkdir -p /tmp/aip-author-example
aip service gen product/tests/fixtures/facereview-mysql/facereview.aip --wire decimal --lang ts --out /tmp/aip-author-example/bindings.ts
aip service gen product/tests/fixtures/facereview-mysql/facereview.aip --wire decimal --lang python --out /tmp/aip-author-example/bindings.py
```

정의 변경 뒤 `aip service diff NEW_DEFINITION --against OLD_DEFINITION --wire decimal`을 실행한다. 실행 digest, 전체/읽기 전용 fingerprint, 변경 member 이름, row/field policy 및 exposure 변화가 표시된다. `impact=requires-review`는 호환/비호환을 결정하지 않았다는 뜻이다. `identical-definition`도 live DB 또는 구성의 일치를 증명하지 않는다. 실제 migration plan과 적용 전 승인·schema fence는 별도로 필요하다.

실제 API 실행은 [SDK](SDK.md), [EXECUTION](EXECUTION.md), [MANAGED-EXECUTION](MANAGED-EXECUTION.md)에 따라 격리된 테스트 배포에서 한다. 오류는 `aip explain-code WIRE.BAD_VALUE --json`으로 확인한다. 필수 검사를 끄거나 토큰·실제 사용자 데이터·미확정 쓰기를 새 key로 재전송하지 않는다.

## AI 작성·수정 평가

동일한 시작 정의와 테스트 fixture를 두 개 이상의 에이전트에 제공한다. task별 acceptance를 고정한다: 공개 읽기 추가, 타입이 있는 수정, durable operation, 권한 실패. 각 agent는 check → catalog/explain → gen → 격리 실행 → diagnostics → 최소 수정 → 재실행 순서로 진행한다. 기록: CLI/SDK/agent revision, 최초 성공 여부, 수정 횟수, 실제 테스트 성공 수, 토큰 사용량(측정 가능한 경우), 실행 시간과 정책 실패. 성공률 또는 토큰 절감은 실제 비교 결과가 생긴 뒤에만 주장한다.

이 명령 예시의 fresh-checkout 실행은 이번 변경에서 수행하지 않았다. 지속 검증은 공식 CLI/SDK smoke와 같은 artifact에 연결해야 한다.

### Declaration versus deployed availability

`aip service catalog` and `explain-operation` are offline definition reports: `availabilityScope: declared-only`, `adapterChecked: false`, `dependenciesChecked: false`. Generated SDK descriptors describe declarations, not a promise that every deployment implements them. The authenticated `/capabilities` catalog uses the same operation descriptors and fingerprint, but adds `availabilityScope: configured-route`, adapter name, and per-operation `available`. PostgreSQL and configured relational adapters use their own deployment checks. A non-PostgreSQL adapter without a synchronous operation handler reports sync operations unavailable, while durable jobs require a configured provider, worker and authenticator. A true value is neither authorization nor a dependency health check, nor proof that every declared transition, expression or extension callback is supported. Use the actual route response and the adapter support documentation for those details. Existing generated SDK fingerprints are unchanged.
