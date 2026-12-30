# FaceReview MySQL 읽기 포팅 fixture (WBS 7.2.3)

원본 FaceReview 서버(new-facereview@7948b7e721837fdb73c427cb54e12cad4ec2d5af)의 RDB 모델 11개를 실제 MySQL 스키마 위에서 AIP로 읽는다.
실험 baseline이며 운영 서버와 같다는 주장은 하지 않는다.

| 파일 | 출처 |
|---|---|
| `schema.sql` | 고정 revision의 SQLAlchemy 모델을 `db.metadata.create_all`로 MySQL 8.4에 만든 뒤 `SHOW CREATE TABLE`로 뽑은 11개 표. 사람이 고치지 않았다 |
| `db-defaults.sql` | 이 포팅이 추가한 DBA 단계. 원본은 `created_at`·`updated_at`·`is_deleted` 같은 값을 Python(`default=`, `onupdate=`)에서 채워 표에 DB default가 없다 |
| `seed.sql` | 이 시험용 행. 숨김 영상, 플래그 NULL 영상, 삭제된 댓글, 음수 포인트, 비로그인 시청 기록을 일부러 넣었다 |
| `facereview.aip` | 11개 resource의 읽기 정의, 사용자 쓰기 조각(댓글 생성·수정·soft 삭제, 좋아요·북마크·영상 요청 생성), 관리자 권한 조각(사용자 비활성화·권한 변경, 요청 거절, 댓글·영상 soft 삭제) |
| `mapping.json` | 필드 이름과 실제 열 이름(`id`→`video_id` 등) 대응. 스키마 이름은 시험이 덮어쓴다 |
| [이전 수동 관리자 비교 스크립트](https://github.com/winterholic/Application-Intent-Protocol/commit/60e029fa0156158145d804f0f1593e8ed3c63552) | 같은 방식의 권한 비교(원본 `admin_required`·`super_admin_required`와 AdminService 효과). 5명(GENERAL 2, ADMIN 2, SUPER_ADMIN 1)으로 확인 |
| `reference/writes.py` | AIP 제품 HTTP 쓰기 경로와 고정된 DB 결과 조건을 검사하는 product-side helper. 원본 SQLAlchemy 함수를 직접 호출하지 않으므로 단독으로 원본 대조라고 부르지 않는다 |
| `slice13d-seed.sql`, `slice13d-video_distribution.json`, `slice13d-youtube_watching_data.json`, `slice13d-golden.json` | 추천 목록 대조용 결정적 시드(`reference/slice13d_make_seed.py`가 만든다)와, 원본 서비스가 같은 데이터에서 낸 답(`reference/slice13d_oracle.py`가 전부 일치한 뒤에만 쓴다) |
| `slice13e-seed.sql`, `slice13e-golden.json` | 관리자 목록 대조용 시드(`reference/slice13e_make_seed.py`)와 원본 `AdminService`의 답(`reference/slice13e_oracle.py`가 전부 일치한 뒤에만 쓴다. 알려진 차이 2건은 AIP쪽 기대값) |
| `reference/compare.py` | 원본 앱의 SQLAlchemy 쿼리와 AIP 응답을 같은 질문으로 비교한 1회성 하네스. 경로·접속 정보는 그 실행 환경의 것이다 |

## MySQL adapter 테스트 실행

`mysql_facereview_reads`는 실행자가 직접 만든 전용 MySQL 8.4 컨테이너에서만 실행한다. `AIP_TEST_MYSQL_URL`에는 loopback·고포트의 해당 컨테이너 관리자 role URL을, `AIP_TEST_DATABASE_URL`에는 test-support의 필수 빌드 가드에 쓰는 별도 전용 PostgreSQL URL을 지정한다. MySQL fixture는 컨테이너 안에 임시 데이터베이스를 만들고 지운다. 두 URL 모두 공유 서버나 서비스 DB를 가리키면 안 된다. 이 PostgreSQL URL은 이 MySQL 테스트에서 PostgreSQL 기능을 검증한다는 뜻이 아니다.

```sh
cargo test -p aip-cli --features aip-cli/mysql --test mysql_facereview_reads -- --ignored
```

실행 전에 위 두 변수를 현재 Run에서 직접 만든 격리 컨테이너로 설정한다. 이 명령은 MySQL 8.4 제품 통합 경로를 검증한다. MariaDB 호환은 WBS 7.2.1 adapter 게이트다. 이 fixture의 MySQL 쓰기 검증을 위해 별도 MariaDB 게이트를 만들지 않는다.

### 기존 시간 컬럼의 정밀도 (후보 검증 중)

원본 `schema.sql`의 `TIMESTAMP`·`DATETIME`은 소수 초 정밀도 0이다. 선언된 서버 시계 `now`를 쓰는 전이와 비조건부 생성·갱신 효과는 현재 main의 MySQL 후보 구현에서 채택된 뷰의 실제 컬럼 정밀도로 변환한 뒤 저장값과 비교한다. 명시적으로 입력하거나 다른 필드에서 복사한 시간은 여전히 정확히 저장할 수 없으면 `WIRE.BAD_VALUE`로 거절한다. 기존 업무 스키마를 변경하거나 검사를 생략하지 않는다.

전용 MySQL fixture에서 다음 회귀를 실행한다(빌드 가드용 전용 PostgreSQL URL도 위와 같이 설정).

```sh
cargo test -p aip-service --features mysql --test mysql_write_http mysql_temporal_precision_preserves_exact_inputs_and_rolls_back_inexact_writes -- --ignored
```

이 시험은 DATETIME(0/3/6), TIMESTAMP(0), 명시적 시간 입력, 필드 복사, 권한 거절, 전체 롤백 및 다른 시각의 재전송을 다룬다. 테스트 소스 추가 자체는 실제 통과 증거가 아니며, 후보 CI 및 별도 MySQL/MariaDB 검증 결과를 확인해야 한다.

## AIP 쓰기 helper 재현

`reference/writes.py`는 현재 checkout에서 빌드한 AIP 바이너리, 준비한 실행 설정/키, 이 Run 전용 MySQL fixture를 명시적으로 받아야 한다. 기본 경로·계정·DSN은 없다. 세 URL은 loopback과 명시적 비기본 포트를 공유해야 하며 비-root·서로 다른 role이어야 한다. runtime/test URL은 같은 합성 fixture DB를 가리킨다. adopt URL은 같은 MySQL endpoint의 bootstrap DB를 가리킬 수 있다.

필수 환경 변수:

- `AIP_FR_BIN`: 실행 가능한 `aip` 바이너리 절대 경로
- `AIP_FR_RUN_DIR`: `service.json`과 해당 서비스용 `private.pem`이 있는 전용 디렉터리
- `AIP_FR_DEFINITION`: 이 fixture의 `facereview.aip` 사본
- `AIP_FR_ADOPT_DATABASE_URL`, `AIP_FR_RUNTIME_DATABASE_URL`, `AIP_FR_TEST_DATABASE_URL`: 같은 Run 전용 endpoint의 서로 다른 전용 role URL. runtime/test는 같은 fixture DB를 가리킴

Python 3.9과 PyJWT 2.10.1, RS256용 cryptography 44.0.3, PyMySQL 1.1.0에서 실행했다. 실행 전용 환경에 값을 설정한 다음:

```sh
python3.9 product/tests/fixtures/facereview-mysql/reference/writes.py
```

명령 인자/프로세스 목록/로그에 URL을 직접 넣지 않는다. 세 URL 중 하나라도 빠졌거나 기본 포트, root role, 다른 DB/endpoint를 가리키면 DB 연결 전에 종료한다. 이 helper가 확인하는 것은 AIP `/apply` 결과와 고정 조건이다. 원본 메서드 oracle은 고정된 원본 revision에서 별도로 실행하고 그 결과와 함께 해석해야 한다. 전체 Flask/API나 브라우저 journey 검증을 뜻하지 않는다.

## WBS 7.2.4 의미 검증 범위

완료 게이트는 댓글 생성·수정·soft delete와 권한 경계, 좋아요·북마크의 활성/비활성/재활성 저장 상태, 본인 탈퇴의 bounded 자식 정리와 Comment/User soft delete 및 원본의 북마크 보존이다. 제품 `/apply` 검증, 고정 원본 SQLAlchemy 함수 실행, 기존 PostgreSQL/MySQL·감사·멱등·캐시 테스트를 각각 증거로 유지한다. AIP의 명시적 create/remove 호출이 원본의 단일 HTTP toggle route/응답을 복제해야 한다는 조건은 제품 원칙과 7.2.4 계약에 없다. 브라우저 댓글 journey 및 앱 화면 상태는 7.1.3.2.2, 7.1.3.2.3, SDK/UI 전수는 7.2.10의 별도 게이트다. 이 단락은 전체 앱/API parity 완료를 뜻하지 않는다.

## 확인한 것

- DB default 없이 `adopt-external`을 계획하면 `default database 선언에 실제 DB default가 없음`으로 거절되고, `db-defaults.sql` 뒤에는 업무 DDL 0건으로 통과한다.
- 원본 쿼리와 같은 결과(`reference/compare.py`): 기존 읽기 비교에 더해 `AIP_JSON_ONLY=1` 모드는 SQLAlchemy 원본과 실행 중인 AIP HTTP `/read`를 같은 MySQL 8.4 DB에 붙여 DNA JSON 11개 경계를 비교한다. Rust 라이브 통합시험은 `FACEREVIEW_SOURCE_PATH`와 `FACEREVIEW_PYTHON`을 주면 이 모드를 자동 실행한다.
- AIP 쓰기(제품 HTTP 통합시험 및 `reference/writes.py`): 댓글 생성이 UUID v4 id, DB default 플래그, UTC `created_at`을 남기고, 수정은 `is_modified=1`·`updated_at`을 바꾸고, 삭제는 행을 지우지 않고 `is_deleted=1`로 둔다. 남의 `user`로 만들기, 삭제된 영상에 댓글, 익명 생성, 남의 댓글 수정, 이미 삭제된 댓글 재삭제는 거절되고 행이 남지 않는다. 같은 키 재전송은 다시 쓰지 않는다. `(user, video)` 유일 인덱스는 `WIRE.ALREADY_EXISTS`로 확정 거절된다. 영상 요청은 DB default `PENDING`을 쓴다. 원본 의미의 출처는 고정된 원본 서비스 코드 및 별도 SQLAlchemy 메서드 실행 증거이며, helper 자체가 원본 코드를 실행하는 것은 아니다.
- 권한(시험과 [이전 수동 관리자 비교 스크립트](https://github.com/winterholic/Application-Intent-Protocol/commit/60e029fa0156158145d804f0f1593e8ed3c63552), 판정은 호출자 자신의 행): 회원은 자기 행만, ADMIN·SUPER_ADMIN은 전 사용자를 읽는다. 비활성화는 SUPER_ADMIN은 누구나, ADMIN은 GENERAL만이고 같은 트랜잭션에서 그 회원의 댓글을 숨긴다. 권한 변경은 SUPER_ADMIN만, 활성 회원에게만, enum 안의 값만. 영상 요청 거절은 ADMIN 이상이 PENDING에 한 번만. 댓글·영상 soft 삭제는 ADMIN 이상이고 행은 남는다. 거절된 호출은 행을 바꾸지 않는다.
- 비활성화된 회원은 바로 무효 호출자다. 원본 `login_required`가 `is_deleted=False`만 통과시키는 규칙을 모든 정책에 `active(actor)`로 적었다. 이 규칙이 없으면 비활성화한 회원이 자기 행을 읽고 댓글도 쓸 수 있었다(admin.py가 처음에 3건 실패로 드러냄, 시험도 그 줄을 빼면 실패함을 확인).
- 이 과정에서 어댑터 결함 셋을 고쳤다. (1) ENUM 값을 소문자로 바꿔 비교해 `'GENERAL'`을 가진 실제 스키마가 거절됐다. (2) 표현식 기본값 `DEFAULT (UTC_TIMESTAMP())`의 `EXTRA=DEFAULT_GENERATED`를 generated 컬럼으로 오인해 그 표의 쓰기를 거절했다. (3) 런타임 계정에 `CREATE TEMPORARY TABLES`가 없을 때 서버 능력 probe가 서버 결함처럼 보고하던 것.

## 아직 되지 않는 것(조용히 흉내 내지 않고 남긴 차이)

- `Video` 검색은 `title.like`와 `channel_name.like` OR 조건을 AND 필터와 조합할 수 있고, 동일한 row policy·검색 필터를 적용하는 `Video.totalCount` aggregate도 제공한다. 목록과 total은 한 응답에 묶이지 않아 원본 페이지 응답과 호출 형태는 다르다.
- `user_emotion_dna`와 `user_emotion_summary`: `id: User`로 공유 PK/FK를 한 필드에 표현하고 `rows read when id = actor and active(actor)`로 본인 행만 연다. 외부 매핑은 DNA 테이블에만 `shared_pk_without_fk: true`를 명시한다. 이는 원본 DNA DDL에 물리 FK가 없는 사실을 기록하며, 이 opt-in이 있어도 `user_id`에 다른 대상 FK가 있으면 채택이 거부된다. Summary는 기본값(false)으로 원본 User FK의 대상 테이블과 컬럼을 검증하며 FK 제거나 오지정을 거부한다. DNA의 `dna_data`는 JSON 문서 값으로 읽고 문자열 값은 다시 파싱하지 않는다. 원본 DNA 표에는 FK 제약이 없어 orphan 행도 가능하지만 actor ID와 다르면 AIP에서 읽히지 않는다.

MariaDB 11.4.13에서 확인한 `JSON` 열은 catalog에 `DATA_TYPE=longtext, COLUMN_TYPE=longtext`로 노출된다. 이 포팅의 `Json` 선언은 catalog의 실제 JSON 타입을 요구하므로 `dna_data` 어댑션은 `EXTERNAL_SCHEMA`로 거절된다. MariaDB `mysql_read_http` 실행은 별도로 시도했지만 test process의 driver 연결이 `CATALOG_ERROR: MySQL connection failed`로 실패해 HTTP 경로는 검증되지 않았다.
- 2026-10-19: 음수 범위 `Int(-1000..1000)`의 문법 거부를 수정했다. 5가지 정의 형식의 같은 실행 계약과 쓰기 값의 양 끝·범위 초과 검사는 회귀 테스트로 확인한다. `user_point_history.amount`는 원본에서 -1000..1000 같은 범위를 보장하는지 별도 대조하지 않았으므로 범위 없는 `Int`를 유지한다. 이 문법 수정만으로 MySQL 원본 동등성 검증을 추가했다고 보지 않는다.
- Mongo(감정 분포)에 의존하는 목록(`get_all_videos`, 북마크 영상, 검색)과 추천(`home/category`, `home/personalized`, `watch/recommended`)은 `facereview.aip`가 읽기 확장으로 선언하고 [extensions/README.md](extensions/README.md)가 원본 대조를 설명한다. 원본의 Redis 풀 캐시는 쓰지 않고 요청마다 풀을 만든다(오프라인 갱신은 7.2.7). `watch/video`(전 시청자 타임라인 집계와 GET 안의 조회수 증가, 7.2.5)는 [extensions/README.md](extensions/README.md)의 Slice13-F가, `POST home/video/recommend`(서버가 계산하는 `youtube_full_url`과 전역 중복 거절)는 Slice14-G가 설명한다.
- 비활성화된 회원의 요청은 원본의 401(`AUTH_INVALID_TOKEN`)이 아니라 200과 빈 결과(쓰기는 거절)다. 인증은 외부 토큰 검증이고 가시성은 정책이라서다. 상태 코드까지 같게 하려면 actor 유효 조건을 정의 수준에서 선언하는 기능이 필요하다.
- 관리자 목록(WBS 7.2.9, `slice13e-*`): `AdminService.get_users·get_video_requests·get_videos·get_comments`는 `/read`와 관리자 전용 `totalCount` 집계(`User`·`VideoRequest`·`Comment`, 비관리자는 `WIRE.ACCESS_DENIED`)와 행별 집계(`User.watchCount`·`commentCount`, 삭제된 댓글도 센다)로 원본과 같은 58개 답을 냈다(`reference/slice13e_oracle.py`, 62개 사례 중 알려진 차이 2건 포함). 원본의 JSON 모양을 만드는 일은 SDK·UI 층의 몫이라 시험의 `compose`가 한다. **알려진 차이**: 삭제됐거나 `is_deleted`가 NULL인 영상은 `Video` 행 정책이 관리자에게도 숨기므로 그 영상 댓글의 `video_title`은 null이고(`video_id`는 읽힌다), `video` 필터로 그 영상의 댓글을 찾으면 Ref 필터 규칙 때문에 아무것도 나오지 않는다(필터 없는 목록에는 있다). 관리자 요청 승인·dashboard·시스템 상태·더미 데이터는 아직 없다.
- 관리자용 별도 resource. 한 표에 resource 둘을 연결하는 매핑은 어댑션이 거절한다(표당 resource 하나). 그래서 관리자는 같은 resource의 정책(`isAdmin`)으로 풀었고, 그 결과 ADMIN은 사용자 화면의 댓글 목록에서도 삭제된 댓글을 받는다(`is_deleted.eq` 필터로 거를 수 있으나 호출자가 정한다).
- 관리자 요청 승인(영상 생성)은 승인자가 고르는 제목·채널·길이·카테고리가 요청 행에 없어서, 그리고 Mongo 초기 분포 쓰기가 따라와서 정의하지 않았다.
- 좋아요·북마크 취소는 `VideoLike.remove`·`VideoBookmark.remove`로 행을 물리 삭제한다. AIP는 생성과 제거를 분리된 호출로 제공한다. 원본 `WatchService.toggle_like`와 `HomeService.toggle_bookmark`의 단일 토글 호출·응답 계약과는 다르므로 API 전체 동등성을 뜻하지 않는다. 원본 bookmark endpoint와 저장 상태 비교는 WBS 7.2.4 통합 근거에 기록한다.
- 비밀번호 로그인·refresh·logout 등 인증 자체의 이전. MySQL adapter는 서버 확장(워커)을 아직 지원하지 않아 Werkzeug 비밀번호 검사를 AIP 안에서 할 수 없다(7.2.2의 남은 부분).
- 사용자 생성(가입)은 비밀번호 해시를 서버 확장이 만들어야 해서 정의하지 않았다.
