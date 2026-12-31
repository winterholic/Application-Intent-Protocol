# 패키징 예제 두 개

`event-checkin`은 정수 Id와 본인 이벤트의 체크 전이, `folder-notes`는 UUID와 본인 폴더 이름·순서 patch를 사용한다. 둘 다 외부 worker·추가 의존성이 없는 독립 앱 입력이다. 로그인 UI와 사용자를 만드는 API는 포함하지 않으며 actor 행과 principal은 운영자가 준비한다.

checkout root에서 먼저 매니페스트와 앱 입력 파일을 검증할 수 있다. 이 preflight는 Node.js 내장 모듈만 사용하며 SDK 의존성 설치, 네이티브 CLI 빌드, 데이터베이스 연결 또는 배포 파일 생성을 하지 않는다. 각 명령은 같은 `AppContract`를 출력한다.

```sh
node product/tools/app-manifest.mjs product/examples/event-checkin
node product/tools/package.mjs --manifest product/examples/event-checkin --validate-only
node product/tools/app-manifest.mjs product/examples/folder-notes
node product/tools/package.mjs --manifest product/examples/folder-notes --validate-only
```

위 검사는 매니페스트와 참조 파일 경로·무결성 계약에 한정된다. 정의 문법의 실제 컴파일과 실행은 제품 CLI 및 격리 PostgreSQL 검증이 필요하다. 옵션과 입력 경로를 중복 지정하지 않는다. 이름이 `-`로 시작하는 로컬 경로라면 `./-app`처럼 명시한다.

패키지를 만들 때는 SDK 빌드 도구를 한 번 설치하고 **존재하지 않는 앱 밖 출력 경로**를 지정한다.

```sh
npm ci --prefix product/sdk-toolchain --ignore-scripts --no-audit --no-fund
node product/tools/package.mjs --manifest product/examples/event-checkin --out /absolute/new-event-bundle
node product/tools/package.mjs --manifest product/examples/folder-notes --out /absolute/new-folder-bundle
```

각 디렉터리를 대상 서버로 옮긴 뒤 패키지 안의 `tools/app-deploy.mjs install --out <새설치경로>`를 실행한다. [외부 설정·init·serve·ready·변경배포](../APP-DEPLOY.md)와 [Docker/systemd 예제](../DOCKER.md)를 따른다. SDK는 각 패키지의 `sdk/aip-sdk-1.0.0.tgz`, 생성 binding은 `bindings.ts`다.

Node/Python worker를 사용하는 패키지와 실제 실행 예시는 `app-package-e2e.test.mjs`, `app-deploy-live.test.mjs`가 임시 입력부터 생성해 검사한다. 두 입력·중간 bundle은 검사 종료 시 회수한다.

기능별 실행 예제와 쿡북은 [`product/templates`](../templates)와 [COOKBOOK](../COOKBOOK.md)에 있다. 그 README, 색인, 잠금 파일은 정의·단계에서 생성하며 `node product/tools/templates.mjs check`가 오래된 문서를 잡는다.

## 오프라인 작성 예제

[calibration-authoring](calibration-authoring/README.md)은 전이·compose·단독 집계·확장·managed operation을 한 독립 정의에서 탐색하고 검증하는 CLI 작성 흐름이다. 별도 앱/포팅 코드나 DB 설정이 없으며 패키징 또는 실제 서비스 실행 예제가 아니다. [개발자 작업 루프](../DEVELOPER-WORKFLOW.md)와 동일한 정의를 사용한다.

[parcel-authoring](parcel-authoring/README.md)은 같은 선언의 다섯 작성 형식을 직접 비교하고 nullable 부분 수정·고정 전이 조합·atomic 묶음의 실제 local CLI 계약을 확인하는 작은 예제다.
