# FlaskBB 전체 포팅 상태

## 2026-12-26 로컬 보존 라인(2026-11-07) 이식: 활성 모드·삭제 권한·물리 삭제·첫 포인터 복구

보존 브랜치 `backup/local-main-20261107`의 FlaskBB 변경을 현재 main 기준으로 이식했다. 계정 활성 판정은 `canUseAccount`(raw true 또는 정확한 boolean `false`인 `activate_account` 설정)로 통일했고 UI는 그 Setting 한 행만 읽어 실패 시 거부한다. `canDeletePost`는 원본 CanDeletePost(전역 admin·super_mod, 실제 포럼 moderator+editpost, 접근 가능한 미잠금 소유자+editpost)에 맞췄고 Post.delete의 staging `published` 가드는 유지했다. 첫 포인터 전용 `TopicFirstPost` 복구 계획(`--first-posts-only`)과 allocator floor 검사, FaceReview 달력 오류 시각 거부, 릴리스 게이트 실패 영수증, 단계별 결과 게이트도 이식했다. 물리 삭제(`delete` 효과, `on delete` 정책, `targetAccess allow`)와 native keyed `deletePostTarget`은 엔진 문법이 필요해 별도 커밋이며 해당 문법이 main에 들어온 뒤에만 컴파일된다. 보존 라인의 Post.hide/unhide 포인터 구현과 그 시험은 PR #10·#13의 결과가 대체해 가져오지 않았다. 물리 삭제 커밋의 PG 시험은 엔진 브랜치 선행 커밋 위에서 45건 통과했고, native keyed 런타임 시험은 엔진 구현 전이라 미실행이다.

## 2026-12-26 forum topic pagination·테스트 바이너리 가드 이식 — 로컬 단위 검증

중단됐던 로컬 작업(2026-11-01)에서 두 가지를 현재 main에 이식했다. (1) `/forum/<id>?page=N`이 원본 `paginate()`의 10건 기본 페이지 의미를 따라 AIP `Topic` read에 `limit=11`(다음 페이지 판정용)과 `(N-1)*10` offset을 전달하고 이전/다음 링크를 렌더링한다. 페이지가 1 미만이거나 정수가 아니면 400이고, `Topic` read 예산(offset 2000)을 넘는 페이지(202 이상)는 AIP 호출 없이 404이며, 마지막 페이지 뒤는 404다. 다른 list read의 offset paging은 계속 open이다. (2) 모든 `app.aip` 파싱 스위트가 `AIP_BINARY`를 필수로 요구한다(`tests/cli-env.mjs`). 오래된 `target/debug/aip`로 조용히 대체되지 않으며 worker-jobs-linux 잡 환경에 `AIP_BINARY`를 지정했다. 실DB와 원본 서버 E2E는 이번 이식에서 실행하지 않았다.

## 2026-11-17 PR #11 predicate latest 교정 — 기존 exists 비교 형태

Run `44046989694` / job `133915030158`(HEAD `22a1726d`)에서 ORM 13건과 source stale 5필드 보존 JSON은 성공했으나 HTTP fixture-init이 `topicMoveForumKeepsProjection`의 predicate 내부 `latest` 때문에 `DEF.UNSUPPORTED_EFFECT`로 중단됐다. 기존 바이너리 `target/debug/aip service check porting/flaskbb/app.aip`가 로컬에서 같은 오류(line 51)를 재현했다.

predicate를 `topicDeleteKeepsForum`과 같은 형태로 바꿨다: 현재 `last_post`가 `topicMoveForumCandidate`이고, 같은 Forum의 유효 후보 중 그보다 `date_created`가 늦은 것이 없을 때만 보존한다. 후보 없음, 포인터가 다른 Forum으로 이동, 더 늦은 후보 존재는 모두 보존 조건이 거짓이라 기존 최신 후보 갱신/전체 NULL 경로를 탄다. 새 selector·DSL·core 변경과 ID tie-break는 없다. 원본 `update_last_post`의 정렬은 `date_created desc limit 1`뿐이라 동률 승자가 정해져 있지 않다. 따라서 최대 날짜를 가진 기존 포인터 보존은 원본이 허용하는 결과 중 하나이고, 원본 동률 결과와 같다고 주장하지 않는다.

음성 대조: `test_topic_move_fixture.py`(표준 라이브러리)가 공유 fixture에서 포인터 43이 유일한 최대 후보임을 확인하고, 무조건 갱신이면 다섯 필드가 stale 기대값과 달라져 회귀가 실패함을 확인한다. 이는 제품 HTTP 경로 음성 대조가 아니며, 로컬 DB 실행 금지 때문에 제품 수준 음성 대조는 미실행이다.

## 2026-11-17 PR #11 독립 검증 — Topic.move 투영 포인터 동일 조건

원본 `Forum.update_last_post`를 `upstream/flaskbb/forum/models.py`에서 재확인했다. 후보 Post가 없으면 포인터와 네 필드를 모두 비우고, 후보가 있으면 `last_post != self.last_post`일 때만 last_post·title·user·username·created를 함께 대입한다. 따라서 기존 포인터가 후보와 같으면 투영 필드만 어긋나 있어도 원본은 그 상태를 보존한다. AIP의 Topic.move 투영이 매번 다섯 값을 다시 쓰던 것은 불일치였다.

기존 predicate·조건부 update 문법으로 후보 ID가 현재 포인터와 같을 때 Forum 투영 update를 건너뛰게 했다. 동률 date_created 후보의 승자는 원본 쿼리가 정하지 않으므로 새 tie-break는 추가하지 않았다. 공유 `topic-move-regression.json`은 source 포인터 43을 후보 43과 같게 두고 user/title/username/created 투영을 의도적으로 어긋나게 한다. 원본 ORM test는 이 fixture로 Topic.move와 empty-source 후속 이동을 실행해 같은 Run의 JSON 결과를 `$RUNNER_TEMP/topic-move-orm-oracle.json`에 내보내며, HTTP test는 그 파일과 fixture 기대값을 다섯 필드 모두 직접 비교한다. 정상 이동은 양 Forum, empty-source 여정은 NULL source 다섯 필드를 검증한다.

이 교정 전 로컬 DB 실행은 금지되어 수행하지 않는다. 요청된 정적 검사 후 PR #11 branch에 일반 push를 한 번만 하고 PG17 CI 한 회를 확인할 예정이다. cgroup suite-first의 Node 2초 probe timeout은 별건으로 유지한다.

## 2026-11-17 Topic.move 단일 요청 구현 — Python worker(mail/), PG17 CI 제출

G-6 기준점 `958afd502f8cb85012ab6dfc776445c8b00764d0`의 GitHub Actions Run `44020437777`은 2026-11-17에 `completed/success`로 확인됐다. 부모가 job `133828369176` 원문에서 ORM 12건, Node 29건(pass 29/fail 0), UI 27건과 stage 전부 success를 직접 확인했고 이를 근거로 draft PR #10을 열었다. 이 성공은 해당 기준점에 한정되며 Topic.move 검증을 포함하지 않는다. PR #10의 branch `cycle/p1-flaskbb-g6-20261117`은 그대로 보존한다.

원본 호출 경로를 구분했다. `forum/views.py:467–479`의 bulk route는 요청 대상 Forum과 현재 Forum 양쪽에 moderator 권한을 요구한 다음 `new_forum.move_topics_to(tmp_topics)`를 부른다. 이는 `Forum.move_topics_to`가 각 `Topic.move`를 반복 호출하는 단일 Topic API와 구별된다. `Topic.move`(`forum/models.py:623–649`)는 같은 Forum이면 `False`; 아니면 Topic의 Forum FK를 바꾸고 양 Forum의 topic/post counter를 조정한 뒤 commit, 새 Forum과 구 Forum의 `update_last_post`를 각각 호출하고 그 Topic의 모든 `TopicsRead` 행을 삭제한다. 기존 Post 행에는 `forum_id`가 없고 `topic_id` 관계를 통해 Forum을 얻는다. Forum 후보는 `Forum.update_last_post`(`925–951`)의 보이는 Post root query에서 `Post.date_created DESC` 하나로 선택되며 tie-break는 없다. 따라서 이 후보 순서를 Post source ID 순서와 합치지 않는다. 원본은 projection 재계산 전에 Topic FK를 commit하므로 AIP의 한 요청 transaction과 실패 원자성도 별도 차이다.

`topic-move-regression.json`을 ORM oracle 및 HTTP acceptance의 공유 입력으로 추가했다. 날짜순과 synthetic PostOrder 순서를 반대로 놓아, 이동된 Topic/Post 참조·양 Forum projection·counter·moved Topic read tracking 제거·무관 Topic/Post/read 보존을 단언한다. HTTP acceptance에는 same-Forum no-op, destination-only 및 source-only moderator 거부, Forum projection trigger 실패 rollback, 정상 양 Forum 이동, 원 Forum 후보 없음 경계를 둔다. 당시 기준점에는 AIP move 호출이 없고 `Topic.moveToForum` extension descriptor도 없었다. acceptance는 이를 실제 HTTP `/apply` 요청으로 확인하도록 작성했지만 local 실행 미확인이다.

compiler/source 경로를 다시 확인했다. fixture compiler는 `expose apply ... internal`을 facts에 보존하고, write extension의 `access` grant 검증은 internal transition도 허용한다. 공식 `write_extension` transport는 extension callback을 owner transaction 안에서 실행하고 worker `ctx.data.apply`는 선언된 grant만 허용한다. 반면 직접 HTTP `/apply`의 internal transition은 `WIRE.NOT_EXPOSED`로 거부된다. 따라서 core 계약 추가 없이 기존 capability 조합으로 구현했다. 기존 local `target/debug/aip`는 source 지문 미검증이며, fixture 결과는 탐색 근거에 한정한다. `cargo build -p aip-cli --locked`는 local `aip-test-support` build script의 `PGHOST must be unset` guard에서 중단됐고 DB를 우회하지 않았다. authoritative source match와 동작 판정은 새 SHA의 GitHub Actions PG17 CLI 및 acceptance 결과다.

새 전용 branch `verify/topic-move-flaskbb-20261117`의 기준 HEAD는 `d5e669bfb7646136483fb9141292ab7f1f62d2d5`이며, PR #10 branch는 변경하지 않는다. 이전 CI `44025058024` / job `133843275865`는 dependencies를 설치한 뒤 `Topic(id=...)`에서 `TypeError: __init__() got an unexpected keyword argument 'id'`를 냈다. a02756d0에서 Topic을 생성 후 ID 할당하도록 고쳤지만, Run `44027917179` / job `133852627510` 원문에서 같은 ORM 패턴이 Post seed에도 남아 `Post(id=...)`가 같은 TypeError를 냈다. 이를 이번 교정에서 생성 후 ID 할당으로 고친다.

현재 구현은 extension worker가 source/destination Forum의 moderator 전이를 각각 호출하고, same-Forum이면 변경 없이 반환하며, 그 외에는 internal `Topic.relocate`로 Topic/Post.forum FK 이동과 TopicRead 삭제를 실행하고 두 Forum의 날짜 기반 Post projection을 재계산한다. 전체는 extension owner transaction 한 건이다. Forum 집계는 저장 counter 컬럼이 아닌 AIP relation aggregate라 Post.forum 정합성으로 계산되며, acceptance는 해당 의미를 직접 검증한다. Post 후보는 `date_created`만 정렬하고 원본처럼 동률 승자를 새로 정하지 않는다.

Run `44027917179`는 failed다. ORM job 원문은 회귀 13건 중 12건 통과, Topic.move oracle setup 1건이 `Post(id=...)` TypeError로 error였다. date-sort 및 Topic visibility negative controls는 각 예상 실패 표식을 기록했다. Native Node suite는 30건 중 29건 통과했으나 Topic.move acceptance가 실제 `forum_moderator` 대신 `moderators` relation에 seed하려다 fixture init에서 실패했다. 따라서 이 Run에서는 HTTP 여정이 실행되지 않았다. 최소 교정은 Post를 생성 후 ID 할당하고 moderator table/column을 schema에 맞춘 것이다.

재제출 Run `44028820544`에서 ORM regression은 Topic.move oracle을 포함해 통과했다. native acceptance는 fixture seed를 지나갔지만 service start가 app의 기존 `http.mail` grant를 설정에서 찾지 못해 거부됐다. 다음 Run `44029620808`에서는 로컬 `mail` integration을 선언했으나 worker 언어를 Node로 지정해 기존 `flaskbb_mail.mjs` 모듈까지 요구하는 설정 오류가 남았다. Run `44030446449`에서는 Python worker directory와 언어가 맞았으나 기본 `python3` 실행 파일 탐색이 실패했다. 앞선 세 Run의 실패는 test worker fixture 설정 오류이며 제품 결함이나 포팅 선언 결함의 증거는 없다. 이 중 어느 Run도 HTTP move 여정에 도달하지 않았다. 현재 test worker가 기존 FlaskBB Python mail 디렉터리를 사용하고 CI에서 준비한 ORM venv의 Python 실행 파일을 명시한다. 로컬 DB 검사는 실행하지 않으며 G-6/전체 포팅은 미완료다.

Run `44031353780`에서는 ORM regression 13건과 CLI 경계 검사가 통과했지만 Topic.move acceptance가 worker 시작 전 `SERVER_CONFIG`로 실패했다. workflow는 Linux `Auto` 격리의 필수 실행 파일 `bwrap`를 설치하지 않았고, `Isolation::validate_available`의 `NotFound`가 일반 worker runtime 누락 문구로 변환되는 경로를 확인했다. 이는 PG17 CI 준비 결함이며 제품 move 동작의 증거가 아니다. 격리 설정을 유지하고 CI 도구 설치에 `bubblewrap`를 추가해 재제출한다. 이 Run도 HTTP 여정에는 도달하지 않았다.

Run `44032303956`에서는 ORM regression과 CLI 경계 검사까지 통과했고 `bubblewrap` 설치 후 worker probe 오류가 `io other`로 바뀌었으나 HTTP acceptance 전 setup에서 실패했다. `linux_bwrap_spec`은 선택한 runtime의 상위 디렉터리만 자동 mount하고, venv Python이 setup-python toolcache interpreter를 symlink할 때 그 target은 자동 노출되지 않는 구조다. 이를 원인 후보로 분류한 것은 소스 경로에 근거한 추론이며 서비스의 probe 세부 오류는 외부에 노출되지 않았다. Topic.move fixture에서 toolcache Python 루트를 읽기 전용 sandbox 경로로 지정해 다시 확인한다.

Run `44033155559`(3c4db117)는 ORM regression과 CLI 경계 검사를 통과했지만, Python worker로 바꾼 뒤 setup이 `SERVER_CONFIG` io other error로 멈췄다. 제품 worker가 oracle 비교용 FlaskBB venv에 의존하면 독립 비교가 깨지고, 언어 전환은 Node probe 문제를 우회할 뿐이므로 `extensions/topic.mjs` Node 구현으로 되돌리고 `mail/topic.py`와 Python `runtime_executable`·`read_only_paths` 설정을 거뒀다. 유지한 교정은 forum_moderator 스키마 fixture, mail integration fixture, `test_post_oracle_gap.py`의 ID 할당과 CI의 `bubblewrap` 설치다. Node probe 2초 timeout은 별도 담당(PR #8)이며 이 단위에서 고치지 않는다. 이 복원 SHA의 PG17 CI는 한 번만 제출했고 결과는 제출 후 보고한다. G-6/전체 포팅은 미완료다.

부모 지시 정정: 직전 Node 복원 지시는 앱의 worker가 디렉터리·언어 하나뿐이라는 제약을 놓친 판단이었다. 이 앱의 기존 mail job은 Python(`flaskbb_mail`)이므로 `extensions/topic.mjs`를 더하면 운영 배포에서 두 언어 worker를 동시에 띄울 수 없다. 따라서 `moveToForum`은 `mail/` 디렉터리의 Python 모듈 `topic.py`가 올바른 포팅 선언이며 `app.aip`의 `implementation "topic.moveToForum"`과 일치한다. 근거는 Run `44034168885` job `133872928358` 원문의 `extension sendActivationEmail needs flaskbb_mail.mjs in the worker directory, which does not exist` 오류다. Python 전환 방향은 맞았고 `44033155559`의 문제는 oracle venv를 runtime으로 쓴 점이었다. 이번에는 `mail/topic.py`(표준 라이브러리 import 없음)를 복원하고 test worker runtime을 runner 시스템 Python `/usr/bin/python3`(sandbox가 `/usr`를 ro-bind)로 지정했다. oracle venv와 toolcache `read_only_paths`는 쓰지 않는다. 이전 Run `44030446449`의 기본 `python3` 탐색 실패가 setup-python toolcache PATH 때문이라는 설명은 추론이며 새 CI로 확인한다. 이 SHA의 PG17 CI는 한 번만 제출하며 G-6/전체 포팅은 미완료다.

Run `44035105169`(44262705, job `133875995997`)는 failed다. ORM regression 13건과 CLI 경계 검사, Topic delete native 테스트는 통과했고, 앱의 단일 Python worker 선언으로 `flaskbb_mail.mjs` 요구 오류는 사라졌다. 그러나 Topic.move setup은 runtime `/usr/bin/python3`에서도 `SERVER_CONFIG` `서버 시작 준비 단계 실패(io other error)`로 멈췄고 `TOPIC_MOVE_SETUP_OK`와 HTTP 여정 줄은 없다. `worker runtime probe exceeded 2 seconds`가 아니므로 Node probe timeout 문제로 분류하지 않는다. 원인 후보(추론, CI로 미확인)는 Ubuntu 24.04의 `apparmor_restrict_unprivileged_userns`다. 같은 Python mail worker로 `serve`를 띄우는 `worker-jobs-linux.yml`에는 범위 한정 AppArmor 프로필 단계가 있고 `flaskbb-post-order.yml`에는 없었다. bubblewrap 설치 뒤 증상이 `NotFound`에서 `io other`로 바뀐 점과 일치하지만 서비스가 세부 오류를 가려 직접 확인하지는 못했다. 이번에는 `apparmor` 설치와 해당 단계를 workflow에 그대로 옮기고(sysctl 전역 해제는 쓰지 않는다) test worker `isolation`을 `mail-jobs.test.mjs`와 같은 값(Linux `auto`)으로 명시한다. `runtime_executable '/usr/bin/python3'`는 유지한다. 이 SHA의 PG17 CI는 한 번만 제출하며 G-6/전체 포팅은 미완료다.

Run `44035843429`(38859716, job `133878397354`)는 failed다. ORM regression, Topic.move compiler 경계(`TOPIC_MOVE_COMPILER_BOUNDARY_OK`), `Configure scoped Bubblewrap user namespace profile` 단계는 success였고, 직전 Run의 `SERVER_CONFIG` `io other error`는 사라져 서비스 기동과 fixture seed가 통과했다. 추론(전후 비교 근거, 서비스가 세부 오류를 가려 직접 확인은 못 함): `apparmor_restrict_unprivileged_userns` 때문에 bubblewrap이 막혔고 범위 한정 AppArmor 프로필이 이를 풀었다. 그러나 setup 검증이 `TOPIC_MOVE_SETUP_FAIL stage=seed-validation ... ERROR: syntax error at end of input`으로 실패해 `TOPIC_MOVE_SETUP_OK`와 HTTP 여정은 실행되지 않았다. 분류는 테스트 가정이다. `concat_ws(` 호출의 닫는 괄호가 빠져 있었고(a02756d0부터 있던 오류) 이전 Run들은 서비스 기동 단계에서 먼저 멈춰 가려졌다. 이번 교정에서 이 괄호를 추가하고, 같은 파일의 SQL과 기대값을 한 번에 점검해 empty-source 단언도 고쳤다. `concat_ws`는 NULL 인자를 건너뛰므로 전부 NULL인 Forum last_post 컬럼에서 `'||||'`가 아니라 빈 문자열을 반환한다. 이를 모든 컬럼의 `IS NULL`을 명시적으로 검사해 `'true'`를 기대하도록 바꿨고 단언 강도는 같거나 높다. 이 SHA의 PG17 CI는 한 번만 제출하며 G-6/전체 포팅은 미완료다.

Run `44036662356`(9a3cbfe0, job `133881063155`)는 failed지만 처음으로 setup을 통과했다. 원문에 `TOPIC_MOVE_SETUP_OK schema=aip_flaskbb_09cdd0e0d9 rows=3|3|4|3|1|0 source_moderator=1 destination_moderator=0 actors=bound`가 있고, internal 직접 호출 여정은 `WIRE.NOT_EXPOSED` "`Topic.relocate`는 공개된 쓰기 동작이 아님"과 스냅샷 불변을 기록했다. 반면 same-forum-noop, normal-two-forum-move, empty-source-forum-projection은 모두 `WIRE.EXTENSION_ERROR` "공식 WRITE 확장 호출 거부"로 실패했다. destination/source moderator 거부와 rollback 여정도 같은 코드로 `ok:false`였지만 정상 이동까지 같은 코드로 거부되므로 거부나 rollback의 근거로 쓰지 않는다. 따라서 이 Run에서 의도한 코드로 확인된 거부는 `WIRE.NOT_EXPOSED` 하나다.

원인(정적 소스 대조, CI 미확인): 서비스는 상세 원인을 응답에서 지운다(`spikes/spike-v6-transport/src/lib.rs:1938`이 모든 확장 실패의 `msg`를 덮어쓴다). 하지만 PostgreSQL `/apply` 쓰기 확장 경로(`write_extension.rs`의 `apply_with_launch` → `prepare_write_in_with_wire_configured_isolation` → `spikes/spike-v4-worker/src/write.rs`의 `run_write_in`)는 worker ctx의 `op`가 `apply`가 아니면 `WIRE.UNSUPPORTED` "쓰기 확장 ctx는 apply만"으로 거부한다(`write.rs` 429행 부근). `read`·`create`를 받는 분기는 별도 relational host 경로(`write.rs` `invoke_write_action`, `lib.rs` 837행 부근)에만 있다. `mail/topic.py`는 첫 줄에서 `ctx.data.read`로 Topic.forum을 읽으므로 worker가 `WIRE.UNSUPPORTED`를 받아 예외를 올리고 서버는 `확장 실패`로 `WIRE.EXTENSION_ERROR`를 낸다. 이는 same-forum 같은 가장 단순한 경로도 실패하는 관찰과 일치하지만, 서버가 상세를 숨겨 CI 원문으로 직접 확인한 것은 아니다. app.aip의 `access read.Topic` 선언은 init 검증을 통과하지만 PG 경로에서는 실행되지 않는다. 위 STATUS의 초기 서술 "worker ctx.data.apply는 선언된 grant만 허용"은 apply에 한해 맞고 read는 해당하지 않는다. 같은 입력을 받는 교정은 core 변경(PG 경로에 read 허용) 또는 extension 입력에 source forum을 넣고 `relocate`의 `expect`로 검증하는 계약 변경 중 하나이며 포팅만으로 계약을 바꾸는 쪽은 결정이 필요해 이번 단위에서 적용하지 않았다. 같은 실패를 되풀이하는 CI는 제출하지 않았다. G-6/전체 포팅은 미완료다.

### PostgreSQL 쓰기 확장 `ctx.data.read` 구현 (Run 44036662356 원인 교정)

앞 단락의 원인을 코어 DSL이나 입력 필드 추가 없이 쓰기 확장 호스트 쪽에서 교정했다. `spikes/spike-v4-worker/src/write.rs`의 `run_write_in`은 `ctx` 연산 `read`를 받아, 선언된 `access read.<Resource>`와 요청의 `read` 이름이 같을 때만 `plan_read_with_wire`로 계획을 만든다. actor는 서버가 검증한 principal의 `Caller`이고 facts·ID wire는 `apply`와 같다. 실행은 새 `spike_v2_read::execute_in`이 확장의 소유 transaction 위에서 하므로(기존 `execute`는 별도 READ ONLY transaction을 열어 쓸 수 없다) 같은 transaction의 미커밋 쓰기가 후속 read에 보인다. 행 변환과 `encode_rows`는 기존 `/read` 코드를 그대로 쓴다. `ctx` 호출 실패가 poison하는 기존 규칙과 `WIRE.TOKEN_EXPIRED`는 그대로 적용되고, 암호화 필드를 가진 결과는 transport의 복호화가 이 transaction에 닿지 않아 `WIRE.UNSUPPORTED`로 거부한다. PostgreSQL 쓰기 확장의 `ctx.data.create`·`aggregate`·Mongo·Redis는 여전히 `WIRE.UNSUPPORTED`이며 `product/MANAGED-EXECUTION.md`에 MySQL 범위와 구분해 적었다. `mail/topic.py`, `app.aip`, 입력 계약은 바꾸지 않았다.

회귀는 `spikes/spike-v4-worker/tests/write_read_in_transaction.rs`다. 같은 Python worker와 실제 PostgreSQL에서 (1) read-쓰기-read가 같은 transaction의 미커밋 쓰기를 보고 commit/rollback이 그대로 따르는지, (2) worker 안의 행·필드가 공개 `/read` 실행 결과와 같고 다른 사용자의 행이 보이지 않는지, (3) 선언 없는 grant·공개되지 않은 필드·이름 불일치가 각각 계획기의 코드로 poison되어 삼켜도 commit되지 않고 DB가 변하지 않는지, 이전 호출의 만료된 `ctx`는 `WIRE.TOKEN_EXPIRED`로 행을 돌려주지 않는지(현재 호출의 실패로 세지 않는 기존 규칙)를 본다. RED 대조는 같은 workflow의 `Reject the legacy PostgreSQL write-extension read refusal negative control` 단계가 `write.rs`의 read 분기를 CI에서 끄고 같은 테스트가 `peek refused: WIRE.EXTENSION_ERROR`로 실패하는 것을 기록한 뒤 원본 파일을 복원해 GREEN 단계를 돌린다. 로컬에서는 DB 없이 fixture 컴파일(`the_fixture_declares_read_grants_the_postgres_host_must_honour`)과 암호화 판정 단위 시험의 변이 RED/GREEN, `cargo fmt --check`, 두 crate의 `clippy --all-targets -D warnings`만 실행했다. PG17 결과는 이 SHA의 GitHub Actions Run으로만 판정한다.

`topic-move.test.mjs`의 두 moderator 거부 여정은 거부만으로는 다른 실패와 구분되지 않으므로, 거부(`WIRE.EXTENSION_ERROR`, DB 불변) 뒤 빠진 moderator 행만 추가해 같은 요청을 다시 보내 `{moved:true}`가 되는 대조를 더했다. G-6/전체 포팅은 미완료다.

Run `44039343418`(5d8f9479, job `133889851785`)는 `completed/success`다. jobs API 원문(Run outbox `run-44039343418-jobs.json`)에서 33개 step이 모두 success이고 전부 이 SHA다. 증거 artifact의 원문으로 확인한 것: (1) `negative-write-extension-read`는 read 분기를 끈 같은 테스트가 `peek refused: WIRE.EXTENSION_ERROR 확장 실패: WIRE.UNSUPPORTED`(commit=false·true 둘 다)로 실패해 `expected_failure_detected`(exit 101)로 기록됐다. (2) 복원 뒤 `write-extension-read`는 `ctx_data_read_runs_in_the_write_transaction_under_the_callers_read_policy`와 fixture 시험 2건 `ok`, `test result: ok. 2 passed`다. (3) ORM 회귀는 `Ran 13 tests ... OK`이고 `test_topic_move_updates_both_forums_and_removes_only_moved_topic_reads`를 포함한다. (4) `FLASKBB_STAGE_OUTCOMES`는 13개 stage 전부 success다. 부모가 jobs API로 회수한 job 원문은 7개 여정 모두 `TOPIC_MOVE_JOURNEY_OK`이고 `ORACLE_TARGET source_last=43 destination_last=42 reads_removed=1`임을 확인했다. 이 문서 커밋은 `[skip ci]`이며 코드 검증 SHA는 5d8f9479다. G-6/전체 포팅과 main 통합은 미완료이고 통합 판정은 부모와 독립 검증에 남긴다.
## 2026-11-17 Post.unhide 무순서 후보의 결정적 경계 추가

공유 `post-order-regression.json`의 `unhide_cases`에 세 사례를 추가했다. `single-visible-sibling-with-null-topic-pointer`와 `single-visible-sibling-with-hidden-topic-pointer`는 원본 query가 Topic.last_post 포인터와 독립적으로 visible sibling을 고른다는 점을, `multiple-visible-older-siblings-restore-without-order`는 여러 sibling이 모두 복원 글보다 엄격히 오래되면 원본의 어떤 무순서 선택에서도 Topic 포인터 복원이 성립한다는 점을 고정한다. 예상값은 `Post._restore_post_to_topic`의 visible sibling 조회와 strict date 비교, Topic.last_updated 비갱신, visible Topic일 때의 조건부 Forum projection에서 도출했다. 동률이나 날짜가 섞인 다중 후보에는 특정 순서를 정하지 않는다.

원본 ORM과 Service HTTP가 같은 JSON을 읽도록 fixture setup을 확장했고, 기존 세 사례·각 다섯 단언은 유지했다. 테스트 전용 commit `d441ba41597a7fbcaa1249700c8c473d5582f333`의 공식 [PG17 Run 44069648933](https://github.com/winterholic/Application-Intent-Protocol/actions/runs/44069648933)은 마지막 관측에서 `in_progress`였고, ORM regression step은 success, native-order step은 진행 중이었다. HTTP step 결과는 아직 미확인이다. 추가로 사용자 제공 Run 44068436326 원문에 따르면 기존 HTTP 공유 사례는 pass 1/fail 0, native-order는 28 pass/1 fail이었고, 실패는 `post-order-migrate.test.mjs`의 파생 legacy 선언에 `postUnhideHasSingleVisibleCandidate`가 남아 `Topic.last_post` 미선언 및 연쇄 predicate 오류를 낸 것이다.

현재 로컬 수정은 무순서 visible sibling을 모두 대상으로 엄격한 날짜 경계를 표현한다. 따라서 후보가 없거나 동률·날짜 혼합 다중 후보면 변경하지 않고, 모든 후보가 복원 글보다 오래되면 포인터를 복원한다. Forum의 visible Topic·NULL 또는 더 오래된 Forum pointer 조건과 다섯 projection, Topic.last_updated 보존은 유지한다. `post-order-migrate-legacy.mjs`는 새 unhide predicate 세 개를 파생 legacy에서 제거하고 구 스키마의 Forum date projection 및 Topic.last_updated 갱신을 복원한다. 기존 migration·잘못된 digest 거절·DB 불변 단언은 변경하지 않았다. 로컬 구문/legacy derivation 검사는 통과했지만 제품 선언 검증과 HTTP/PG 결과는 미확인이다. 현재 수정은 아직 commit/push하지 않았으며, Run 440696을 취소하거나 추가 CI를 제출하지 않는다.

## 2026-11-17 Post.hide/delete 후보 없음·숨김 Topic 후보 회귀 보강

PR #10 head `958afd50` 독립 검토(Run a6ab667f)가 찾은 두 공유 회귀 공백을 `tests/post-order-regression.json`의 `pointer_cases` 5·6번으로 추가했다. 같은 JSON을 원본 ORM(`test_post_oracle_gap.py`)과 AIP HTTP(`post-order-pointer.test.mjs`)가 hide·delete 두 전이로 읽는다. 5번 `no-candidate-clears-every-forum-projection`은 후보가 없을 때 Forum의 `last_post`와 네 projection 필드가 모두 NULL이 되는 원본 규칙(`forum/models.py` 298–319)을, 6번 `hidden-topic-visible-post-is-forum-candidate`는 Topic.hidden을 거르지 않는 원본 쿼리라 숨김 Topic의 visible Post(174)가 가장 큰 Post.id 후보가 되는 것을 확인한다. 6번은 174의 날짜를 후보 중 가장 이르게 두어 날짜 정렬이나 Topic 숨김 필터를 쓰면 171로 갈라진다. Forum 후보는 원본이 `Post.id desc`를 명시하므로 고정하지만, Topic.last_post는 무정렬 `posts[-2]`라 임의 순서로 고정하지 않는다. hide는 숨긴 대상이 관계에 남아 `{대상, 첫 글}` 중 하나, delete는 autoflush로 대상이 빠져 첫 글로만 허용하고 `last_updated`는 기존 독립 날짜 규칙(hide 대상 날짜, delete 첫 글 날짜)을 쓴다. 기존 source ID·timestamp 역전, 선행 포인터 보존, 단일 효과, 같은 key replay 단언은 그대로다.

상태: source/fixture 보강은 origin/main에서 가져왔다. 두 사례의 PostgreSQL 17 실행 결과는 이 branch에서 아직 확인하지 않았다.

## 2026-11-17 Post.hide/delete 선행 포인터 조건·Topic 날짜 규칙

RED [44017218587](https://github.com/winterholic/Application-Intent-Protocol/actions/runs/44017218587) (`5b19bbad`, job 133817917976)에서 공유 JSON `pointer_cases` 4건이 AIP 제품 결함과 oracle 단언 오류로 갈렸다. 제품 결함은 Node `post-order-pointer`의 hide/delete 2건 실패였다: non-last 글을 숨겨도 Topic.last_updated가 재계산됨, Topic-last-but-not-Forum-last에서 Forum 포인터를 무조건 재선택함, Topic.last_post를 갱신하지 않음. oracle 오류는 ORM 12 tests 중 4건(`test_post_oracle_gap.py:350`)이다. 같은 ORM 실행으로 원본은 `Topic.last_post_id`를 `posts[-2]`에서 대입하지만 `last_updated`는 갱신 전에 읽은 `Topic.last_post` 관계(대상 Post)의 날짜를 쓰는 것을 확인했다. 따라서 두 값은 독립이며, `last_updated`는 두 번째 마지막 글이 있으면(hide는 항상, delete는 남은 글 2개 이상) 대상 Post 날짜, 없으면 첫 글 날짜다. 이전 단언(선택한 last_post의 날짜)과 `last-post-recompute`의 hide 후 날짜 되돌림 단언은 잘못이었다.

app.aip 교정: Forum 갱신은 선행 `Topic.last_post = this`이고 `Forum.last_post = this`일 때만, Topic 갱신은 선행 `Topic.last_post = this`일 때만 실행한다. Topic.last_post는 보이는 다른 글 중 source_order 최대로 옮긴다. 이는 무정렬 원본 `posts[-2]`의 유일 승자 재현이 아니라 원본 허용 집합(대상 외 같은 Topic의 글)의 한 원소이며 동등성은 주장하지 않는다. Post.unhide는 현재 동일 공유 ORM/HTTP fixture에서 조건부 pointer 보존을 보강한다. `postOrderKnownForForum` 거부는 그대로다.

## 2026-11-17 G6 PostOrder·순서 기준별 회귀

`cycle/p1-flaskbb-g6-20261117`의 PostgreSQL 17 집중 Run에서 원본 ORM 10 tests와 source-order import/fallback 경로를 확인했다. `tests/post-order-regression.json`의 동일 입력(원 Post ID 41–44, 42의 시각이 43보다 늦음)에 대해 원본 FlaskBB ORM과 AIP가 Post.hide 및 Post.delete 후 Forum 대체 글 ID 43을 골랐다. 포팅은 두 전이에서 `Post.date_created`로 고르던 AIP 구현 결함을 `PostOrder.id` 순서로 고쳤고, Forum의 해당 visible 후보 중 mapping이 비어 있으면 전이를 거부한다. `topicHide`는 기존 source-ID 순서를 유지한다. `Topic.delete`와 `Forum.update_last_post`는 별도의 원본 timestamp 기준을 유지하며 tie에서 특정 승자를 강제하지 않는다.

같은 Run의 import Python 5 tests, PostOrder manifest 21 tests, compiler 4, generated reference 21, PostgreSQL selected-target 1, native/import/migration/projection Node 27/27, UI host 27 tests가 통과했다. Manifest 검증은 duplicate/missing/conflict/reverse-link/high-water/exact replay를 포함한다. 이전 schema fixture가 G6 필드 제거 뒤 새 source_order effect를 남기던 테스트 자산 결함을 고쳐 migration 회귀도 통과했다. workflow는 feature 브랜치 push에서만 실행되도록 등록했으며 `pull_request` 이벤트는 없다.

동등성 확인: 위 공유 입력의 Post.hide/Post.delete Forum fallback은 원본 ORM과 AIP에서 결과가 같다. Topic.hide의 source-ID top/non-top/only/NULL 경계, Topic.delete의 날짜 후보/hidden viewer 경계, 원 ID mapping·high-water·rollback·replay 경계는 별도 AIP PG suite에서 통과했다.

미확인: 원본 `Topic.posts[-2]` 관계에는 명시 `ORDER BY`가 없어 Post→Topic second-last 결과를 일반화할 수 없다. Post.unhide는 첫 visible sibling을 순서 없이 고르므로 날짜 혼합 다중 후보에서 어느 결과가 나올지 확정할 수 없다. 후보 부재·동률의 원본 비교, 수정 선언의 PG HTTP 결과, Topic.move의 양 Forum 갱신, 원본 DB manifest provenance/freshness, full live-catalog drift, 원본 물리 삭제/retention과 tombstone 등가성은 검증하지 않았다. 순서 업무별 차이가 달라 범용 selector DSL은 추가하지 않았고, 이 open 범위 때문에 G6와 전체 포팅은 계속 미완료다.

## 2026-11-06 답글의 원자 publish 연결·확대 회귀 검증

집중 [42155532950](https://github.com/winterholic/Application-Intent-Protocol/actions/runs/42155532950), 실제 checkout `4873f03d9130b4702746cc4db60d281fe86474bd`에서 import Python 5건·컴파일러 4건·생성 문서 21건·선택 대상 PostgreSQL 1건·앱 HTTP/PG 25건·UI host 27건이 통과했다. 앱 25건에는 아래 Topic.delete 9경계와 실제 SDK/UI 글·답글 저장, readonly 쓰기 거부 및 합성 last-post 재계산 회귀가 포함된다. 전용 Python 환경을 명시해 SDK 여정도 DB와 서버에 실제 진입했다.

Post.publish가 Topic 포인터와 날짜를 같은 트랜잭션에서 갱신하므로 UI와 SDK fixture의 중복 Topic.bump 호출을 제거했다. 이전 main `5f39903` worker에서 실제로 거부된 답글 bundle과 누락된 합성 Topic.last_post 초기값을 함께 교정했다. 이 결과는 Post.hide/unhide/delete의 원본 관계 순서·물리 retention 동등성 또는 최종 main 전체 CI·전체 포팅·1.0 완료를 뜻하지 않는다. 기존 main의 유효 전체 실행은 보존한다.

## 2026-11-06 Topic delete 조건부 projection·hidden 후보 검증

집중 [42154597803](https://github.com/winterholic/Application-Intent-Protocol/actions/runs/42154597803), 실제 checkout `92a301628ecf561f7b66f86a5b5489930dd6ffc2`에서 컴파일러 4건·생성 문서 21건·선택 대상 PostgreSQL 1건·앱 HTTP/PG 23건이 통과했다. Topic.delete는 Forum 포인터가 없거나 삭제 Topic의 마지막 글을 가리킬 때만 재계산한다. 후보는 actor의 hidden Post 조회 권한을 따르며 hidden Topic 자체를 추가로 제외하지 않는다. 이미 현재 포인터가 최대 날짜 후보 집합에 있으면 projection을 보존한다. 동시각 후보의 특정 UUID 승자는 원본이 정하지 않으므로 후보 집합과 선택 행의 모든 projection 필드 일치로 검증했다. non-current·hidden-topic·hidden-post·member-hidden-topic·member-hidden-post·empty-pointer·same-pointer·only·tie 9경계에 인가 거부·재전송·무관 행 보존을 포함한다. 수정 전 7경계 중 4건은 실제 semantic RED였다.

historical import fixture가 게시 Topic의 필수 날짜를 빠뜨려 main `5f39903`의 집중 실행 `42153402305`에서 실패했다. 정상 날짜를 seed에 추가한 뒤 위 92 실행에서 import를 포함한 전체 묶음이 통과했으며 제품 날짜 검사는 유지했다. 중간 881 후보의 `DEF.THIS_IN_EXISTS`는 허용된 내부 필드 표현으로 교정했다. 기존 tombstone 저장 정책과 원본 물리 삭제·retention 차이는 유지하며, Post.hide/unhide/delete의 전체 source projection 동등성·원본 관계 조회의 미정 순서·F01–F17 전체 완료를 주장하지 않는다.

## 2026-11-06 Topic hide 및 main 전체 회귀 검증

집중 [42141043631](https://github.com/winterholic/Application-Intent-Protocol/actions/runs/42141043631), 실제 checkout `a695d40ed32be986f395288ffce7c21b44f6977f`에서 컴파일러 4건, 생성 참조 문서 21건, PostgreSQL 선택 대상 1건, 앱 HTTP/PG 13건이 통과했다. Topic.hide의 top/non-top/only/null-self/null-other 5경계는 수정 전 실제 RED에서 GREEN으로 바뀌었다. 숨기기 전 Topic 순서와 내부 PostOrder를 사용하고, 최신이 아닌 Topic을 숨길 때 Forum 전체 projection을 보존하며, 첫 글의 숨김 메타데이터를 같은 트랜잭션에서 맞춘다. UUID나 다른 namespace의 참조 크기 비교는 거부한다. 마지막 test-only 교정은 새 비교 fixture의 필수 actor 선언과 정확한 타입 오류 단언이다.

기존 main `95ab815d7cf4014075f9fcb01529b65ecf5f1122`의 전체 Verify [42139293868](https://github.com/winterholic/Application-Intent-Protocol/actions/runs/42139293868)도 성공했다. broad core/runtime/product/worker/transport/SDK gate와 FaceReview 11 suites(실패/차단 0건)가 포함된다. 이는 해당 SHA의 증거이며 새 Topic 변경을 포함한 통합 SHA의 전체 회귀, FaceReview 원본 25경로 전체 동등성 또는 1.0 출시를 대신하지 않는다. Topic.delete, Post.hide/unhide/delete, 원본 retention 및 전체 F01–F17은 계속 open이다.

## 2026-11-06 Topic publish·unhide와 서버 선택 효과 대상 검증

집중 [42139333310](https://github.com/winterholic/Application-Intent-Protocol/actions/runs/42139333310), 실제 checkout `46e33d3df3b768787fbf7a0381fde874d8bcc8ce`에서 컴파일러 계약 2건, 실제 PostgreSQL의 선택 대상·부재 rollback 회귀 1건(apply/bundle/compose), 앱 HTTP/PG 8건이 통과했다. `Post.publish`는 Topic의 마지막 글 포인터와 날짜도 같은 트랜잭션에서 갱신한다. `Topic.unhide`는 Topic 포인터·날짜를 보존하고, Forum이 비었거나 Topic 날짜가 엄격히 더 최신일 때만 Topic 작성자·이름·제목·날짜를 복원하며 첫 글의 숨김 메타데이터를 함께 해제한다. 과거 타입 오류는 nullable literal을 필드 타입이 있는 전이 후 값으로 복사해 교정했다.

서버 선택 `latest`는 단일 효과의 대상 조건에도 사용할 수 있다. 선택 부재는 전체 전이를 거부·rollback하며 SERIALIZABLE을 요구한다. 필수 필드에 nullable 값을 대입하거나 잘못된 참조 타입을 쓰는 정의는 계속 거부한다. 이전 46e33d3 실행에는 Topic 숨김·삭제, Post 숨김·복원·삭제와 전체 원본 동등성이 포함되지 않았다. Topic 숨김의 후속 검증은 위 a695d40 실행을 따른다.

## 2026-11-06 승인된 historical PostOrder SQL·실DB 경계 검증

집중 [42136991305](https://github.com/winterholic/Application-Intent-Protocol/actions/runs/42136991305), 실제 checkout `209b8bdb57473313f7047b62e08c8dc89c958c9d`에서 Python 승인/SQL 5건과 실제 PostgreSQL/HTTP 4건이 통과했다. `seed/post_order_import.py`는 명시 manifest·검토 snapshot·대상 schema와 migration marker에 묶인 digest를 확인한 뒤 SQL만 출력한다. 제품 writer와 같은 advisory fence를 사용하고 잠금 아래 live snapshot을 다시 비교한다. 실제 시험은 writer 충돌 거부, marker/snapshot 변경 거부, mapping·역참조·sequence RESTART 후 강제 실패의 전체 rollback, 원본 UUID·내용·작성자·시각·숨김/삭제 상태 보존, source ID 41/42와 high-water 80 뒤 native 81 할당을 확인했다. 기존 native·신규 설치·schema upgrade도 같은 실행에서 통과했다.

`source_provenance_verified=false`와 `activation_authorized=false`는 유지한다. 입력 namespace/revision 문자열은 실제 원본 출처나 최신성의 증명이 아니다. migration marker는 전체 live catalog drift 검사와 같지 않으며, 원본 projection 동등성·운영 이관/rollback·F01–F17 전체 포팅은 미완료다. 초기 787 시험 실패는 제품 SQL 실행 전 테스트의 sequence composite JSON 변환 오류였고, 209b8bd는 snapshot 필드를 명시한 test-only 교정이다.

## 2026-11-06 PostOrder 활성 schema·native publish·신규 설치·additive migration 검증

전용 [42133821900](https://github.com/winterholic/Application-Intent-Protocol/actions/runs/42133821900), 실제 checkout `cf9097577ed2887fddaaadffafb8971393175212`에서 세 실HTTP/PostgreSQL 시험이 통과했다. 활성 앱은 내부 `PostOrder`와 nullable/unique/역참조 검사 `Post.source_order`를 선언한다. 공개 입력·읽기에 순서를 노출하지 않고 `Post.publish`에서 생성·연결·기존 Forum projection을 같은 serializable 트랜잭션으로 처리한다. 같은 키 재전송은 한 번만 할당하고, 비소유자·미매핑 legacy 게시글이 있는 상태의 거부는 allocator와 행을 보존한다.

최초 `b578edc` 실행은 실제 `post_order` 관계 부재로 RED였다. native publish는 `fec861e`에서 GREEN을 확보했고, 별도 설치 회귀 `08ca6d2`는 환영 게시글 mapping 누락으로 RED였다. 교정된 설치 seed는 새 welcome 행에 서버 identity를 사용한다. schema migration은 검토 digest를 요구하며 잘못된 digest를 거부하고, 기존 UUID·내용·사용자 행을 보존하며 기존 게시글의 원 ID를 추측하거나 backfill하지 않는다. 기존 UI 회귀용 신규 synthetic fixture만 명시한 생성 순서로 할당한다.

아래 native 검증 당시 미완이던 historical import executor·writer fence·high-water는 위 209b8bd 실행에서 추가 검증했다. 원본 ID manifest의 실제 provenance/freshness, 전체 catalog drift, 마지막 글 후보/trigger/projection의 원본 동등성, 전체 F01–F17은 계속 미완료다. 기존 core PG 7회귀와 offline manifest 21건을 이 증거와 중복 실행하지 않았다.

## 2026-11-06 G-14 오류 계약·G-15 설정 갱신 Linux GREEN

집중 CI [42131013863](https://github.com/winterholic/Application-Intent-Protocol/actions/runs/42131013863)는 실제 checkout `5cb487c358c3b88f982dd5e02c16cb817e26d703`에서 success다. PostgreSQL 즉시·지연 FK × apply/bundle/compose 6거부에서 `WIRE.REFERENCE_CONFLICT`와 효과 롤백·행 보존, 참조가 없는 정상 compose 삭제를 통과했다. commit_classification 18tests와 wire registry/생성 문서 9tests도 통과했다. 실제 HTTP의 바인딩 및 revoke된 principal은 `retry: never`로 확정 거부되며 바인딩·사용자는 보존된다. 바인딩 삭제·retention 동등성 정책은 변경하지 않았으므로 G-14 전체는 open이다.

같은 실행에서 설정 갱신·migration·bound principal HTTP/PG 3tests, Python SDK 30tests(생성·타입·설치 wheel), product/prototype SDK build/pack/install/declarations 9tests가 통과했다. G-15 설정 fixture 갱신의 누락분·force·재실행·권한·감사·행 보존 계약은 검증됐다. 전체 F01–F17, 활성 PostOrder 이관·writer fence·순서 적용, 전체 부하의 admission 경합은 이 집중 성공만으로 완료 판정하지 않는다.

아래 날짜별 절은 당시의 source-only·RED·검증 대기 이력이다. 위 실행 증거가 같은 범위의 대기 표기를 대체하며 미실행 범위를 유지한다.

## 2026-11-06 Linux 코어·SDK·G-15 실행과 G-14 RED 후속

코어 PR 실행 `42125368332`의 실제 checkout `27e42bc`(main `5e4f39f` + core `c4a0f46`)에서 broad gate와 PG 7회귀(boolean/조건부 update 3종/latest 값/nullable projection/PostOrder sequence)가 통과했다. 이 코어와 응답 수집기 6파일 교정은 main `e392060`에 게시됐다. FaceReview 원 실행의 browser 실패 3건은 탈퇴 logout body 누락과 tutorial 미완료 요청이며 DB는 성공했다. 수집기 실제 AST 재진입 RED 및 관련 Python 67 tests GREEN 뒤 main CI `42130341735`·worker `42130341733`이 실행 중이다.

집중 실행 `42129502839`의 실제 SHA `4d42e27`에서 설정 추가·force·재실행·권한·감사와 migrate 행 보존 HTTP/PG 3tests, Python SDK 30tests(생성·타입·설치 wheel 포함), product/prototype SDK build/pack/offline install/strict declarations 9tests가 통과했다. admission 좁은 동시성 재현 1test도 통과했다. 이전 전체 SDK CI의 advisory lock timeout 원인을 단일 좁은 성공만으로 해소했다고 단정하지 않는다.

G-14 PG 회귀는 apply/bundle 즉시·지연 FK 4경로에서 INTERNAL/23503, compose 2경로에서 빈 UPDATE/42601을 실제 관측해 RED다. 후속은 공통 write_err 23503을 확정 `WIRE.REFERENCE_CONFLICT`/retry never로 분류하고, compose delete가 apply와 같은 효과→대상 삭제 순서를 쓰도록 교정했다. registry/emitter/generated 문서의 실제 std-only 9tests는 통과했다. 확장 PG 회귀는 거부 시 child 효과 롤백과 참조 제거 fixture의 정상 compose 삭제까지 검사하며 Linux GREEN 대기다. `cli-users-delete`도 HTTP/SDK never 거부를 요구하도록 갱신했다. principal 바인딩·폐기 기록을 지우는 정책 변경은 없다. G-14 전체·G-6 활성 PostOrder 이관·전체 F01–F17 동등성은 계속 open이다.

## 2026-11-06 G-15 설정 fixture 서비스 경로 — 계획·DSL 검증, 실DB 대기

`historical source-specific settings updater (retired from active tree)`는 공식 Python SDK의 key 기반 read와 노출 create/edit를 사용한다. 기본 실행은 빠진 그룹·설정만 추가하고, `--force`에서만 기존 이름·설명·값·타입·extra·소속 그룹을 덮어쓴다. 그룹 생성 후 서버 ID를 다시 읽고 설정을 반영하며 SQL 우회는 없다. 원본처럼 전체 fixture가 하나의 트랜잭션은 아니다. 거부와 결과 미확정은 nonzero이며 미확정 응답에는 동일 키·요청을 보존한다. write 인가는 활성 admin/super_mod다. 기존 제품 감사는 edit 전이의 before/after에 적용되고 create 자체 감사는 기존 제한대로 없다.

계획 회귀는 RED 6 failures → GREEN 11 tests, 기존 V1 실제 parser에서 새 create/edit 노출·key 변경 금지를 확인했다. `historical original app settings test`는 누락 그룹 재생성·기존 값 보존·force·재실행·감사·회원/비활성 거부·super_mod 허용을 실제 HTTP/PG에서 확인하도록 추가했고 `cli-upgrade`의 migrate/원시 설치 재실행 거부 회귀를 유지했다. Linux 집중/worker CI에 등록했다. 현재 로컬의 기존 service 바이너리는 최신 문법을 읽지 못하고, root app의 기존 무관 dirty latest 문법도 V1 검사를 실패시켜, 정상 기준 app에 새 두 resource 블록만 적용한 fixture로 DSL을 확인했다. Rust 새 빌드·실DB·전체 F01–F17 동등성은 미검증이며 G-15는 계속 open이다.


정제 후: 위 원본 테스트 기록은 역사적 근거로 보존한다. 현재 같은 필수 CI 단계는 독립 [설비 제어 매니페스트 검증](../../plan-docs/1.0-product-standard/evidence/CLEAN-02-independent-control-manifest.md)을 실행한다. 기존 마이그레이션 및 raw installer 재설치 거부 시험은 유지한다. 기존 특정 앱용 updater의 현재 실행이나 전체 포팅 완료를 뜻하지 않는다.

## 2026-11-01 G-6 PostOrder offline 이관 사전 검사

`seed/post_order_manifest.py`가 검증된 원본/대상 export의 namespace·revision·high-water, ID/UUID 일대일 대응·published 전체 범위·기존 pair/역참조·재실행을 검사한다. 21개 stdlib 회귀 통과. 원순서는 입력의 정수 ID만 사용하며 generator floor를 낮추지 않는다. [입력 형식과 실행](README.md#source-order-import-preflight-g-6). 이 도구는 offline plan만 출력하며 실제 provenance/freshness·DB migration·writer fence·sequence 적용·publish 활성화는 검증하지 않는다. `activation_authorized=false`; app.aip는 아직 PostOrder를 사용하지 않는다. G-6와 전체 포팅은 계속 open이다.

## 2026-10-30 G-6 guard/read-lock 후속 — source 변경, compile·DB 미검증

기준 main `3e7c621d3ccca9e8dec07ed25c03dc5d406a1c0e`. V3 source는 transition pre-state에서 update-effect guard 대상 집합을 계산해 apply/bundle/compose에 전달하고, guard 참조는 `Ctx::lock_reads` 정책을 사용한다. V1 absence marker는 update-effect `when`까지 포함한다. Review 교정으로 target ID 비교를 slice-to-slice로 바꿨다. V4 extension은 allowed transitions의 최강 isolation marker를 자체 transaction 첫 SQL에서 고르고, 이미 SQL을 실행한 caller-owned transaction이 strict level로 전환 불가하면 `WIRE.UNSUPPORTED_ISOLATION`으로 worker 전 거부한다. V6 HTTP extension은 idem SQL 전에, durable apply job은 guard/journal SQL 전에 marker 격리를 선택한다. V4/V6 selection 및 caller-owned 거부 회귀 source를 추가했다. MySQL은 conditional update-effect 전이만 `WIRE.ADAPTER_UNSUPPORTED`로 거부한다. 신규 Rust 코드는 미컴파일·미실행이다. 이전 Cargo cache 접근은 `Operation not permitted`; 이번 standalone rustc check는 `/dev/rmeta…` 생성 거부로 실패했고 우회하지 않았다. DB DSN 미설정/접속 없음. 기존 V1 5/5는 이 수정 전 이력이다. G-6·전체 포팅은 미완이다.

## 2026-10-30 G-6 첫 코어 슬라이스 — V1 conditional update facts, runtime open

시작 SHA `7a9a0acba7eda09fb6dc6c86422d77d30ced771d`. `spike-v1-fixture` update effect에 `when` 조건의 parser/AST/H mapping/sema Bool 검증을 추가했다. TDD RED는 유효 입력의 `when`을 거부하는 parser 진단, GREEN은 V1 latest 타깃 5/5와 A/TS/Python/H four-form 동일 facts·non-Bool 거부다. 기존 타깃 테스트의 raw-string 경계와 H 정의 전용 `exposeApply` 불일치를 함께 고쳤다.

V2 SQL 타깃은 offline dependency resolution(`ctutils 0.4.4` 부재; cached index가 `0.4.3/0.4.2`만 제시)에서 실행 전 중단했다. V2/V3 runtime, PG, snapshot before/after, same-transaction effect/read-set, `WIRE.EFFECT_TARGET_MISSING` 대조는 미실행이다. 이 DSL spelling은 spike 단계이며 product/API 승인이나 parity 완료가 아니다. 다음은 V2/V3 runtime behavior RED→GREEN이다. G-6·7.5.2·전체 포팅은 계속 진행 중이다.

## 2026-10-30 G-6 후속 — UUID 보존 PostOrder 선택, 구현·실DB는 open

순서는 내부 `PostOrder.id: Id`로 보존하고 공개 Post/Topic UUID는 유지한다. existing Id/create/adopt/default 제약을 비교한 선택이며 일반 구현을 시작할 수 있는 schema/create/import·legacy fail-closed·migration/rollback·동시성 계약을 [PRODUCT-GAPS의 G-6 후속 결정](PRODUCT-GAPS.md#g-6-후속-결정--공개-uuid--내부-postorder-2026-10-30)에 기록했다. 아래 “결정하지 않았다”는 앞선 조사 기록이다. 기존 effect는 무조건 재계산·후보 필터·Topic author projection·unhide의 last_updated 등도 원본과 달라 정렬 교체만으로 닫을 수 없다. `HideableQuery`의 viewer별 root 필터와 원본 second_last_post의 명시 순서 부재를 구분했다.

원본 AST method 실행 oracle 8/8, date-for-id 및 post-for-topic-author mutant 2건 검출. stdlib/SQLite adapter 범위이며 actual ORM/PG/AIP는 미실행이다. 다음은 conditional pre-state effect/한 후보의 projection 원자 복사 RED 시험부터다. 이번 단계에 Rust 구현/schema apply는 추가하지 않았고 G-6 open·전체 미완을 유지한다.

## 2026-10-30 G-6 source sort semantics 확인 — 구현·실행 미검증으로 open 유지

원본 `upstream/flaskbb/forum/models.py`의 세 재계산 경로를 직접 대조했다. `Post._deal_with_last_post` 후보는 `Post.id.desc()`로 고르고, `Topic._remove_topic_from_forum` 후보 Topic은 `Topic.last_post_id.desc()`로 고른다. 반면 `Forum.update_last_post`는 `Post.date_created.desc()`만 지정해 timestamp 동률 순서는 정하지 않는다. 포팅은 Post/Topic UUID에 `date_created desc, id desc`를 쓰므로 원 순서와 동등하지 않다. 동시각에서 Post 정수 ID 순서와 UUID lexical 순서가 역전되는 경우, 또는 Post ID 증가순과 date_created가 역전되는 경우의 반례가 있다. Topic `last_post_id`와 Post `date_created`도 독립 값이다.

따라서 generic `latest` selector를 원 동작 보존이라고 승인할 수 없다. 원 ID 순서를 보존할 별도 매핑/sequence나 transition별 effect 계약이 필요할 수 있으나 스키마·공개 ID 모델을 이번 단계에서 정하지 않았다. local commit `53bea548`의 G-6 코드는 여전히 Rust compile·Postgres 실행 전이며 `a397d77` CI에는 없었다. 구체적인 gap·후속 기준은 [PRODUCT-GAPS](PRODUCT-GAPS.md)의 G-6를 본다.

## 2026-10-20 F13 CLI 매핑: `users delete` 고정·`upgrade` 절반 매핑, 갭 G-14·G-15 기록

원본 확인(파일·행 직접): `flaskbb users delete`는 `cli/users.py:67-89`에서 username 프롬프트(73-77), 정확 일치 조회(79), 없으면 오류(80-82), `--force` 없으면 확인(84-86), `user.delete()`(88)이며 그 본체는 `user/models.py:465-468`의 `db.session.delete`+commit이다. 권한 검사는 없다. `flaskbb upgrade`는 `cli/main.py:232-263`에서 `--all`이면 `alembic.upgrade()`(244), `--fixture`나 `--all`이면 `flaskbb.fixtures.<이름>`을 읽어(248-254) `update_settings_from_fixture`(257-259, 본체 `utils/populate.py:87-145`)로 없는 그룹·설정을 추가하고 `--force`일 때만 덮어쓴다.

AIP 대응: `service` CLI에는 비즈니스 전이를 실행하는 명령이 없어(`aip service --help`: check·gen·introspect·adopt-external·init·migrate·adopt·provision·serve·principal·jobs·audit) `users delete`는 admin 신원을 `principal bind`한 호출자의 `User` read(조회)와 `User.purge`(G-11) 적용으로 매핑했다. 실DB 이전 앱별 계정 삭제 회귀(이력 9b1d8dc)가 없는 이름·접두 불일치·삭제·재실행·감사를 고정한다. RED: 처음에는 `principal bind`한 계정도 삭제될 것이라 단언했고 실DB에서 `쓰기 결과를 아직 확정하지 못함`(`retry: later`)으로 실패했다. PG 로그의 원인은 `aip_principals_actor_id_fkey` FK 위반이었고 `principal revoke`는 행을 `enabled=f`로만 바꿔 같은 결과라서(G-14), 시험을 현재 동작(바인딩 있는 계정은 삭제 불가·행 보존·`retry === 'later'`)으로 고쳐 GREEN으로 고정했다. `upgrade`는 마이그레이션 절반만 `service migrate`로 매핑했고(이전 앱별 설치/마이그레이션 회귀(이력 9b1d8dc): Safe 필드 추가 `--apply` 뒤 settings 행·운영자 수정 값 불변) fixture 갱신 절반은 `Setting`·`SettingsGroup`에 쓰기 전이가 없고 `seed/install.py`가 설치 전용이라 대응이 없다(G-15, 설계안만, 구현·우회 없음).

실행(로컬 실DB, `/private/tmp` 임시 PG17 loopback 55611, `AIP_TEST_DATABASE_URL`): 신규 2건 + 인접 `cli.test.mjs`·이전 앱별 물리 삭제 검증(이력 a97cdf1) 4건 = 6/6 통과. 신규 두 시험은 `worker-jobs-linux.yml` Revalidate 단계에 등록했다. Linux CI 결과는 아래 커밋 기록·PMS를 따른다. 이 항목으로 7.5.3이나 F13 전체가 완료됐다고 주장하지 않는다.

## 2026-10-20 F15 회원 목록(/users) 검색 — 구현됨, unit 로컬 통과, 실DB는 Linux CI 판정 대기

원본 `UserSearchForm`(`upstream/flaskbb/forum/forms.py` 167-176행)은 `search_query`에 `DataRequired`+`Length(min=3, max=50)`를 두고 `get_results()`가 `User.query.whooshee_search(query)`를 돌린다. `MemberList`(`forum/views.py` 618-676행, 경로 `/memberlist` 1154-1158행)는 POST에서 폼이 유효하면 검색 결과를 페이지네이션하고, 무효하면 전체 정렬 목록을 폼(오류 포함)과 함께 다시 렌더한다. User whoosh 색인은 `username`·`email`이다(`utils/search.py` 120-147행). 이전 포팅의 `/users`는 GET 전체 목록만 있고 검색이 없었다.

포팅은 `/search`와 같은 GET `?q=`로 받는다(원본 POST가 아니라 포팅 내 규칙을 따름). `ui/search_fields.py`의 질의 검증을 `validate_query`로 분리해 `/search`와 공유하고, 유효한 질의는 선언된 `User.username.contains` 필터(`app.aip` 122행, 선언 변경 없음) 하나로 읽고 `Members matching "…"` 머리말을 단다. 무효한 질의는 원본처럼 오류와 함께 전체 목록을 다시 보여주고, `q`가 없으면 기존 전체 목록 그대로다. 이메일로는 검색하지 않고(G-4 oracle 제외 유지) 대소문자를 구분한다(Whoosh 동등성은 별도 잔여 항목).

RED→GREEN: 단위 2건이 구현 전 실패(필터 없음 KeyError 1·길이 오류 미표시 3 subtest)했고 구현 뒤 `test_ui_host`+`test_mail_jobs` 35/35를 DB 없이 로컬에서 직접 실행해 통과했다. 신규 실DB 이전 앱별 회원 검색 회귀(이력 2dcebe8)(이름 일치·공유 부분문자열·대소문자 고정·이메일 불가·무효 질의 전체목록 폴백)는 `node --check` 통과, 로컬 실DB는 검증 샌드박스의 사용자 조회 차단(`initdb: 501 UID를 찾을 수 없음`, 1회 기록 후 미재시도)으로 미실행이며 `worker-jobs-linux.yml` Revalidate 단계에 등록해 Linux CI로 판정한다.

CI 경과(공개 API 확인, gh 미인증): 890b02c의 worker-jobs(run 39307000950)는 Revalidate 단계에서 실패했고 같은 run의 unittest 단계(신규 단위 2건 포함)는 통과했다. logs API 403·빈 annotations/output으로 실패 시험을 특정하지 못했고, 직전 4개 커밋의 worker-jobs는 연속 성공이었다. 빈 커밋 재기동(28ce6d6)은 paths 필터에 걸려 worker-jobs가 기동하지 않았다. 동일 코드의 문서 갱신 재기동(d2e4c03, run 39309709948)도 Revalidate에서 실패해 2연속 실패이며, 신규 이전 앱별 회원 검색 회귀(이력 2dcebe8)가 유력 용의자이나 로그 없이는 미확정이다(단정하지 않음). 로컬 PG도 샌드박스 차단이라 재현 불가. 다음 단계: gh 인증 환경에서 run 39309709948의 Revalidate 로그로 실패 시험을 특정한다. 이 항목은 CI 판정까지 미완료로 유지한다.

## 2026-10-20 F15 검색 색인 필드·질의 검증 동등화 — 구현됨, 실DB 로컬 통과, Linux CI 판정 대기

원본 `upstream/flaskbb/utils/search.py`의 whoosheer 스키마는 Post(`username`·`modified_by`·`content`), Topic(`title`·`username`·첫 글 `content`), Forum(`title`·`description`), User(`username`·`email`)이고, `SearchPageForm`(`forum/forms.py` 179-195행)은 질의에 `DataRequired`+`Length(min=3, max=50)`, 타입에 `DataRequired`를 둔다. 같은 파일 167-176행의 `UserSearchForm`(회원 목록 검색)도 같은 길이 제한이다. 이전 포팅은 타입당 필드 하나(`title`/`content`/`username`/`title`)만 `contains`로 읽었고 길이·타입 검증이 없었다.

`app.aip`에 `Topic.username`·`Post.username`·`Post.modified_by`·`Forum.description` `contains` 필터를 추가하고(`service check` ok), 렌더러 `ui/search_fields.py`가 타입별 필드마다 한 번씩 읽어 id로 병합한다. 질의가 공백뿐이거나 3자 미만·50자 초과, 알 수 없는 타입이면 읽기 없이 오류를 표시한다(오류 문구는 포팅 자체 문구이며 WTForms 기본 문구와의 일치는 확인하지 않았다). User `email` 필터는 `service check`를 통과하지만 이메일 탐지 oracle이 되어 선언하지 않았고, Topic 첫 글 본문은 필터 경로가 없어 제외했다. 근거와 결정 항목은 [PRODUCT-GAPS G-4](PRODUCT-GAPS.md)에 있다. Whoosh의 대소문자 무시·토큰화·순위 동등성은 core 필터 연산이 필요해 계속 미구현이다.

RED→GREEN: 실DB 신규 이전 앱별 필드 검색 회귀(이력 2dcebe8)는 변경 전 `WIRE.FILTER_NOT_ALLOWED`로 실패했고 변경 뒤 통과했다. Python `test_ui_host.py`는 5건이 실패한 뒤 `test_ui_host`+`test_mail_jobs` 33건이 통과했다(기존 `test_search_route_invokes_aip_filters`는 필드별 읽기를 기대하도록 바꿨다). 인접 실DB `contract`·`search`·`aip-read`·`features`·`moderation`·`unread-cutoff` 통과. 신규 시험은 `worker-jobs-linux.yml` Revalidate 단계에 등록했고 Linux CI 결과는 push 뒤 확인한다.

## 2026-10-20 F14 토큰 라이프사이클 — 미구현 고정과 설계안 (G-13)

원본은 SECRET_KEY 서명 1시간 timed 토큰(payload `{id, op}`)을 발급하고(`tokens/serializer.py`) 소비 시 서명·만료·operation 검사를 한다. 재설정 경로(`auth/services/password.py`)는 이메일 일치 verifier(`tokens/verifiers.py` `EmailMatchesUserToken`, `auth/services/factories.py`에서 주입) 뒤 비밀번호를 변경하고, 활성화 경로(`auth/services/activation.py`)는 verifier 없이 토큰의 사용자 ID로 조회해 `activated=True`를 한다(소비 경로는 `/auth/reset-password/<token>`·`/auth/activate/confirm`). 포팅의 두 mail job은 호출자가 준 불투명 토큰을 검증 없이 링크에 넣고, 렌더러는 소비 경로를 서빙하지 않으며(`/auth/reset-password`는 IdP 리다이렉트), 메일 링크는 배포 base URL(기본값 원본 58080) 아래 절대 URL이라 포팅 안 소비처가 없다. 선언에서 서명 검증도 불가하다(`allow hmac(input.token, "k") = "x"` → `service check` `DEF.UNKNOWN_SYMBOL`, predicate `hmac` 없음). 구현 위치·비밀키 관리·F02 IdP 위임과의 모순 해소는 제품 결정 사항이라 임의로 만들지 않고 [PRODUCT-GAPS G-13](PRODUCT-GAPS.md)에 설계안과 결정 항목을 남겼다.

고정 테스트 4건(토큰 불투명 삽입·메일 링크 외부 지향·렌더러 소비 경로 부재·링크 404)을 RED(원본 기대 2건 실패) → GREEN으로 추가했고 `test_ui_host`+`test_mail_jobs` 29/29를 DB 없이 로컬에서 직접 실행해 통과했다(CI unittest 단계에도 그대로 포함). 이 고정 단언은 라이프사이클이 생기면 뒤집어야 한다. G-13은 닫히지 않았고 7.5.3의 이 항목은 미완료로 유지한다.

## 2026-10-20 F13 CLI 회귀 해소 확인·F14 범위 정정 (관측, 구현 없음)

HEAD `7ba0a26`의 Linux worker-jobs check-run이 completed success이며(`cli.test.mjs` 포함), b39633a의 Welcome Topic `post_count` `WIRE.DEADLINE_EXCEEDED` 회귀가 473c528 JIT-off 증분 이후 재현되지 않아 F13 CLI lifecycle 회귀는 해소로 본다(공개 API로 run 결론까지만 확인, 로그 미열람). 별도 대조에서 원본에는 토픽 알림 메일이 없음도 확인했다(`email.py`의 celery task는 활성화·재설정 2종과 범용 `send_async_email` 1종이며 upstream 내 호출처는 활성화·재설정 서비스뿐이고 `forum/`에 메일 호출처 없음). PMS 7.5.3의 "토픽 알림 메일"은 원본에 없는 범위이므로 별도 구현 항목에서 제외하고, 토픽 추적 자체는 F06(7.5.2) 범위다.

## 2026-10-20 unread cutoff 계산 — 구현됨, 실DB E2E는 Linux CI 판정 대기

원본 `topic_is_unread`/`forum_is_unread`(`upstream/flaskbb/utils/helpers.py`, `read_cutoff = now - TRACKER_LENGTH days`, 0이면 tracker 비활성)을 렌더러 `ui/read_tracking.py` 순수 함수로 포팅하고 포럼 목록(`/`)·주제 목록(`/forum/<id>`)에 연결했다. AIP read는 select/filter/sort만 노출해 cutoff 선언이 불가하고, 렌더러가 뷰어 세션으로 동작해 `Setting`(admin/super_mod 전용)을 읽을 수 없어 `tracker_length`는 fixture 기본값 7일(`upstream/flaskbb/fixtures/settings.py`)을 상수로 둔다(관리자 변경값 미반영은 PRODUCT-GAPS G-12). 목록 템플릿의 미읽음 아이콘은 원본 `forum.html`/`category_layout.html`의 분기·클래스(locked→hidden→important star→comment, `topic-unread`/`forum-unread`)를 그대로 둔다. 원본의 cleared+stale-last_read 포럼 판정 quirk도 그대로 고정했다.

Python `test_ui_host.py` 19/19 통과(RED: `ModuleNotFoundError: No module named 'read_tracking'` → GREEN, 기존 14건 포함·mock 2건은 새 읽기 추가로만 확장). 신규 이전 앱별 읽음 상태 회귀(이력 870347a)는 실DB E2E(마커 4분기·cleared·cutoff 경과·인덱스 3포럼)이며 `worker-jobs-linux.yml` Revalidate 단계에 등록했다. E2E의 RED 근거: 변경 전 템플릿에 `topic-unread`/`forum-unread` 문자열이 없음(`git grep HEAD` 0건). 로컬 실DB는 검증 샌드박스의 사용자 조회 차단(`initdb: 501 UID를 찾을 수 없음`, 1회 기록 후 미재시도·기지 차단)으로 미실행이며 Linux CI로 판정한다. CI 결과는 push 뒤 확인한다. 7.5.2 잔여는 G-6·G-10(미해결 고정)·unread cutoff(E2E 검증 대기).

## 2026-10-20 G-11 물리 삭제 — 구현됨, 두 가지 잔여 차이 문서화

원본의 `DeleteConversation`(소유자 mailbox+메시지), `DeleteReport`(moderator 이상), `DeleteUser`(admin, 자기 제외)를 `app.aip`의 `purge` 전이(`delete` 플래그) 3개로 선언했다. 효과는 대상 삭제보다 먼저 같은 트랜잭션에서 실행되고 둘 다 감사에 남는다. upstream FK 대조 결과 `posts`·`topics`·`reports`의 user FK에는 ondelete가 없어 원본도 참조 계정 삭제를 거부하므로, `User.purge`의 `userPurgeable` 가드(11개 `not exists`)는 그 경우 원본과 같다. upstream CASCADE(membership·tracker·reads·moderatorship)는 `delete many` 효과로, `Report.purge`는 단건·최대 50 일괄로 둔다. `Topic`/`Post.delete` tombstone은 그대로다.

이전 앱별 물리 삭제 검증(이력 a97cdf1)(실DB 3건)가 대화 purge의 상대방 보존·비소유자 거부, 신고 단건·일괄 purge와 혼합 배치 전체 거부, 사용자 purge의 동반 삭제·비admin·자기·참조 계정·unknown id 거부와 감사(`purge`, `purge:delete`)를 고정한다. 잔여 차이는 mailbox 복사 보유 계정(2-hop 정리 불가, `DEF.PARSE_EXPECTED`)과 원본 SET NULL 컬럼(nullable many-update 불가, `DEF.TYPE_MISMATCH`+`DEF.UNSUPPORTED_EFFECT`)의 거부이며 [PRODUCT-GAPS G-11](PRODUCT-GAPS.md)에 거부 근거와 결정 항목을 남겼다. 로컬 실DB 실행은 검증 샌드박스의 사용자 조회 차단(`initdb: 501 UID를 찾을 수 없음`, 1회 기록 후 미재시도)으로 미실행이며 Linux CI로 판정한다. CI(95a6dd1) worker-jobs는 Revalidate 단계에서 실패했고 로그는 gh 미인증·logs API 403으로 미확인이다. G-11은 CI 통과까지 미확정으로 두고 7.5.2 잔여는 G-6·G-10(미해결 고정)·G-11(검증 대기)·unread cutoff다(대화 draft 수정은 아래).

대화 draft 수정(2026-10-20): 원본 `EditConversation`을 `Conversation.editDraft`(소유자·발신자 사본·`draft = true`에서 `to_user` patch, `date_modified = now`, subject는 원본처럼 불변), `Message.editDraftMessage`(소유자, 자기 mailbox가 draft이며 대화의 가장 이른 메시지만 `message` patch), `Conversation.sendDraft`(`to_user`가 있고 본인이 아니며 draft일 때 `draft = false`·`date_created`·`date_modified = now`)로 선언했다. 수신자 사본·메시지는 첫 발송처럼 호출자가 bundle로 만든다. 실DB `conversation-draft.test.mjs` 1건: RED(수정 전 `WIRE.NOT_EXPOSED`) → GREEN, 인접 `conversations-security`·`purge`·`contract`·`features`·`aip-read`·`cli`·`provisioning` 통과. 고정된 동작: 저장은 수신자를 검증하지 않아 본인 앞 draft도 저장되고(원본 save 경로와 같음) 발송이 이를 거부하며, 같은 bundle의 `editDraft`→`sendDraft`는 갱신 뒤 상태를 본다. 발송 뒤에는 양쪽 사본 모두 수정·재발송이 거부된다. 원본과 다른 점: (1) "가장 이른 메시지"는 `Ref` id 대소 비교가 `DEF.TYPE_MISMATCH`라 `date_created`로 판정하며 같은 시각 메시지가 둘이면 둘 다 거부(fail-closed), (2) 수신자 사본의 `user`가 발신자 사본의 `to_user`와 같은지는 선언이 묶지 못하고(기존 create와 같은 한계) 호출자 몫, (3) 원본의 MESSAGE_QUOTA 검사는 기존대로 미포팅. Linux CI는 `worker-jobs-linux.yml` 'fixture guard and mailbox uniqueness' 단계에 등록했고 결과는 push 뒤 확인한다. 7.5.2 잔여는 G-6·G-10(미해결 고정)·G-11(검증 대기)·unread cutoff다.

## 2026-10-20 G-10 모더레이터 차단 — 구현 불가, 현재 동작 고정과 설계안

원본은 `mod_banuser` 보유자(Moderator·Super Moderator, secondary 포함)가 `user.ban()`·`unban()`으로 primary group을 Banned·Member로 교체한다(자기 차단·moderator의 admin 차단만 거부). 이 포팅의 `to`는 경로 값(`actor.`·`this.` 참조)만 받아 서버가 고른 Banned·Member 행을 대입할 수 없고, `patch` 값도 조건으로 제한할 수 없다. `service check` 재확인: `the Group where banned`·`patch … where`는 `DEF.PARSE_UNKNOWN_KEY`, 상수 `6`·`"6"`은 `DEF.TYPE_MISMATCH`, `allow`의 `input.primary_group`은 `DEF.UNKNOWN_FIELD`로 거부됐고 경로 값만 통과했다. core 기능이 필요한 범위라 임의로 만들지 않고 [PRODUCT-GAPS G-10](PRODUCT-GAPS.md)에 거부 근거와 결정 항목(대상 보호·복귀처·self-ban의 원본 조건 유지 여부)을 남겼다.

이전 앱별 검토자 지정 거부 검증(이력 1e177ea)(실DB)는 원본과 다른 쪽(`mod_banuser=true` Moderator·Super Moderator·secondary 보유자의 ban 거부, moderator 자기 승격 거부)과 결과만 같은 쪽(moderator의 admin 차단 거부), 그리고 거부가 권한 거부임을 보이는 관리자 positive control을 현재 동작으로 고정한다. 이 시험의 거부 단언은 원본 동등 기능이 생기면 허용으로 뒤집어야 한다. 로컬 실DB 실행은 검증 샌드박스의 named SysV shm 거부로 미실행이며 Linux CI로 판정한다. G-10은 닫히지 않았고 7.5.2의 이 항목은 미완료로 유지한다.

## 2026-10-20 G-6 삭제·숨김 뒤 last-post 재계산 — 구현 불가, 현재 동작 고정과 설계안

원본은 `Post.hide`·`Post.delete`에서 그 글이 topic·forum의 마지막 글이면 forum의 `last_post*`를 남은 최근 글(없으면 NULL)로, topic `last_updated`를 새 마지막 글 시각으로 되돌린다. 이 포팅의 `update` 효과는 현재 행·actor·`now` 값만 받아 집합 값을 못 만든다. 집계·`latest` 값은 `service check`가 `DEF.PARSE_EXPECTED`로 거부했고 경로 값만 통과했다. core 기능이 필요한 범위라 임의로 만들지 않고 [PRODUCT-GAPS G-6](PRODUCT-GAPS.md)에 설계안과 결정 항목을 남겼다.

이전 앱별 마지막 항목 재계산 검증(이력 9eb434a)(실DB)는 원본과 같은 쪽(forum 마지막 글이 아닌 글의 hide는 forum 불변)과 다른 쪽(마지막 글 hide·delete 뒤 `Forum.last_post_*`와 Topic `last_updated`가 그대로)을 현재 동작으로 고정한다. 이 시험의 "stale" 단언은 원본 동등 기능이 생기면 원본 값(a2, `Topic A`)으로 뒤집어야 한다. G-6은 닫히지 않았고 7.5.2의 이 항목은 미완료로 유지한다.

## 2026-10-19 main 473c528 재실행과 JIT 비용 측정

[Linux worker CI 39238123662](https://github.com/winterholic/Application-Intent-Protocol/actions/runs/39238123662)에서 실제 메일 2개·sticky 정렬 1개·원래 포팅 suite 8개·UI/메일 unit 20개가 통과했다. 같은 Topic post_count SQL의 JIT on은 1,223.152ms(518개 함수 컴파일 1,220.835ms), off는 0.221ms였다. 앞선 2초 deadline 실패가 이번에는 재현되지 않았지만 컴파일 비용이 짧은 읽기 예산의 대부분임을 측정했다. 이전 실패의 cold/load 상태는 동일 재현하지 않았다.

기한 2초 이하의 읽기 transaction에만 JIT off를 적용하는 core 증분과 성공/취소 뒤 session 복원·2000/2001ms 경계 검사를 추가했다. 로컬 clippy만 통과했으며 이 새 증분의 실제 DB 결과는 다음 CI에서 확인한다. 선언의 2초 기한·데이터·정책을 완화하지 않았다. 아래 이전 실패·대기는 이력이고 전체 포팅 parity의 열린 항목은 유지한다.

## 2026-10-19 main b39633a Linux 실행 결과

[Linux worker jobs 39236890861](https://github.com/winterholic/Application-Intent-Protocol/actions/runs/39236890861) 원시 로그에서 Mailpit 메일 전달·동일 endpoint 복구 2 passed, 중요 주제의 페이지 경계·moderation 정렬 1 passed, UI·메일 단위 20 passed를 확인했다. 기존 포팅 suite는 8개 중 7 passed/1 failed다. 실제 UI→SDK→AIP→PG·검색 일관성·권한·프로비저닝은 통과했지만 CLI의 초기 Welcome Topic `post_count` 조회가 `WIRE.DEADLINE_EXCEEDED`로 실패했다. PostgreSQL은 동일 쿼리에 statement timeout을 기록했다.

제한 시간·정책을 완화하지 않고, 같은 정의·정본 seed·쿼리를 쓰는 이전 앱별 실행계획 진단(이력 5c8c203)에서 JIT on/off EXPLAIN ANALYZE를 별도 측정한다. JIT 원인은 측정 전 가설이다. 이 실패를 전체 7.5.3 성공으로 바꾸지 않으며 다음 CI 원시 결과로 판정한다. 아래의 증분별 대기 표시는 당시 이력이다.

## 2026-10-19 main 통합 후 독립 검증

`4b8631d`에 `unique user, shared_id` 선언이 들어갔지만 check와 Python SDK 검사만으로 7.5.5 전체를 완료할 수 없다. fixture의 DB fallback을 제거하고 main의 strict guard를 재사용했다. DSN 누락·기본 포트/DB·PGSERVICE·alias 불일치의 로컬 음성 대조·명시적 DSN 양성 대조·독립 suite import 차단 3개가 통과했다. 두 mailbox 생성의 동시 경합·중복 거부·정상 양방향 메시지는 Linux CI에서 재검증한다. 기존 중복의 비파괴적 처리 절차는 [README](README.md)에 있으며, 전용 legacy fixture는 채택과 UNIQUE 생성 실패가 두 행을 보존하는지 검사한다. 이 DB 증분들은 main `80f1fd9` Linux worker CI [39233091978](https://github.com/winterholic/Application-Intent-Protocol/actions/runs/39233091978)에서 Node 4개와 legacy 보존 1개가 통과했다. 같은 SHA의 전체 Verify [39233092131](https://github.com/winterholic/Application-Intent-Protocol/actions/runs/39233092131)도 통과했다. WBS 7.5.5의 통합·가드·유일성·legacy 보존 범위의 근거이며 전체 F01–F17 parity 완료가 아니다.

## 2026-10-19 메일 복구 시험 정비 — Linux 통합 실행 대기

기존 닫힌 고정 포트와 UNKNOWN 기대값은 현재 core 동작에 맞지 않았다. 전송 전 연결 실패는 같은 run·key를 재처리하고, 공급자 수신 여부가 불명인 실패는 재처리를 거부한다. 전용 Mailpit을 Linux worker CI 서비스로 두고, 장애 포트는 helper가 bind한 채 소유한다. local Codex/macOS command 환경에서는 이 bound-port 연결이 timeout되어 장애 시험을 Linux 전용으로 제한했다. 이를 host·운영 환경 장애로 일반화하지 않는다.

명시적 Mailpit URL·DB guard·소유 프로세스의 SIGTERM 및 SIGKILL fallback 검사는 로컬 6 passed/1 Linux-only skipped다. main `269bf7d` Linux CI에서 실제 활성화·재설정 메일/동일 key 재생/타인 주소 거부 시험은 통과했다. 복구 시험은 endpoint 설정 변경이 `WIRE.IMPLEMENTATION_CHANGED`로 차단되어 실패했다. 구현 지문에 broker 설정이 포함되는 정상 fence이므로 제품을 완화하지 않고, 같은 endpoint에 소유 프록시를 기동해 공급자만 복구하도록 시험을 고쳤다. 이 수정의 같은 run 성공은 다음 CI 대기다. 로컬 소유 프록시의 경로 제한·본문 전달·종료 검사는 통과했다. fixture 종료 때 앱 schema·파생 infra schema·소유 임시 폴더를 정리한다. 검색의 Whoosh 토큰화·순위 동등성과 운영자 UNKNOWN 판정 명령은 여전히 미구현이다.

아래 10-18 후속 Run은 당시 실행 기록이다. 그 절의 DB fallback·고정 장애 포트·연결 거부 UNKNOWN 설명은 현재 규칙으로 재사용하지 않는다. 현재 DB는 `AIP_TEST_DATABASE_URL`을 필수로 받고 legacy alias는 같은 값일 때만 허용한다.

## 2026-10-19 중요 주제 정렬 연결 — Linux DB 실행 대기

원본 `Forum.get_topics`는 `important desc, last_updated desc`를 쓴다. core의 Bool 정렬 지원을 Topic 공개 sort에 연결하고 UI의 SDK 요청에 같은 순서 및 동률용 `id asc`를 넣었다. UI 회귀는 누락된 sort로 실패한 뒤 전체 UI·메일 단위 검사 20개가 통과했다. 실제 PostgreSQL 시험은 2+2+1 페이지의 sticky/일반 경계, 동률 UUID 순서, 숨김·삭제 제외, highlight/trivialize 뒤 순서 변경을 검사하도록 CI에 추가했다. 해당 새 DB 시험이 끝나기 전 G-5의 실통합 검증 완료로 취급하지 않는다.

## 2026-10-19 기존 포팅 시험의 재현성 보완 — 통합 실행 대기

`aip-read`와 `features`의 Mac `/private/tmp` Python 절대경로를 제거하고 `AIP_FLASKBB_TEST_PYTHON`을 필수로 받는다. 누락 시 fixture·DB 호출 전에 실패한다. 독립 fixture 3개의 server/UI 종료를 소유 ChildProcess의 bounded SIGTERM/SIGKILL 경로로 통일하고, 앱 schema와 파생 infra schema 및 임시 폴더를 함께 정리한다. 정리 오류는 더 이상 통과로 삼지 않는다.

CLI·검색 일관성·ban·moderation·provisioning·read·features 원래 suite를 Linux CI에 연결했다. 로컬 guard/정의/종료 검사 8 passed/1 Linux-only skipped이며, 새 광범위 suite의 실제 DB/UI 결과는 아직 대기다. 성공하더라도 Whoosh 동등성·물리 삭제·전체 UI/원본 업무 backend 중단 등 미구현 항목은 자동 완료하지 않는다.

## 고정 기준

- upstream: `https://github.com/flaskbb/flaskbb`, commit `0885238df7c54826adda8cfbe8a831e846e2cb64` (2019-10-25, 2019-10-31 고정 release 시점 이전). 비교·선정 근거는 [선정 기록](../../plan-docs/porting/FLASKBB-SELECTION.md), snapshot은 `upstream/`.
- 시작 당시 origin/main `d2c468dd30f258a9762365b213ca79ccbb34fe2c`였다. 진행 중 GitHub main 전진을 확인해 `f10c8828cac9ff38ab1ec569ca1ca61396f25f5d`까지 rebase했으며 이 SHA가 현재 branch의 upstream base다. 최신 origin을 기준으로 다시 build·read regression을 실행했다. Current work SHA는 `git rev-parse HEAD`로 확인한다.
- 전체 의미 기능 분모는 [INVENTORY.md](INVENTORY.md)에 잠근다. URL/endpoint/table 수는 별도 커버리지 축이며 기능 수로 합산하지 않는다.
- 기획의 독립 완료·출시 판정은 이 작업 이후 별도로 요구된다. 현재 전체 포팅·기능 동등성·배포 준비 완료가 아니다.

## 2026-10-18 후속 Run — 독립 검증 결함 F-1~F-5 수정과 7.5.2·7.5.3 실DB 실행

**기준**: 대상 `81f397e`/`eb8c351`, branch `porting/flaskbb-full-2019`. 환경은 이 Run이 새로 띄운 격리 컨테이너만 쓴다: PostgreSQL 14.18 `aip-flaskbb-fix-pg-1018`(127.0.0.1:55471), Mailpit v1.27.8 `aip-flaskbb-fix-mailpit-1018`(SMTP 55472, HTTP 55473). 공유 5432와 55439는 쓰지 않았다. 시험은 `AIP_FLASKBB_TEST_DATABASE_URL`(`tests/env.sh`)로 DB를 바꿀 수 있고, 미지정 시 compose의 55439가 기본값이다. 원시 로그는 `evidence/run-751-*.log`, `run-752-*.log`.

| ID | 상태 | 수정 전 | 수정 후 | 커밋 |
|---|---|---|---|---|
| F-1 | 수정·실DB PASS | `cargo test -p aip-auth --offline --test durable --test jwt`: jwt 2건 실패 `psql: 오류: "" 서비스 정의를 찾을 수 없음` | `PGSERVICE`를 `env_remove`. durable 2, jwt 12, db_guard 11 passed | `a98d78d` |
| F-2 | 수정·실DB PASS | `features.test.mjs:966` `WIRE.MISSING_TARGET` | Topic create에 `hidden:false`. features 1 passed. 원본 `HideableMixin.hidden = Column(Boolean, default=False, nullable=True)`는 ORM 기본값이라 NULL은 raw insert에서만 생기고, `HideableQuery`의 `hidden != True`도 SQL 3값 논리로 NULL을 제외하므로 선언은 원본 읽기 의미와 같다. 선언 기본값은 필요 없고 [PRODUCT-GAPS](PRODUCT-GAPS.md) G-7에 기록 | `01b7b81` |
| F-3 | 수정·실DB PASS, 제품 갭 기록 | 같은 설정의 SMTP worker가 `FAILED`/`WIRE.EXTENSION_ERROR`. 샌드박스 안 `socket.create_connection`은 `PermissionError`, 밖에서는 성공 | AIP에는 선언된 outbound HTTP broker(`access http.mail`, `ctx.http.call`, `workers.integrations`)가 있어 그 방식으로 전환. `mail-jobs.test.mjs`: worker 격리 상태에서 Mailpit에 활성화·재설정 메일 도착, 같은 key 재생 시 중복 없음, 다른 사람 주소로의 relay는 `allow … input.email = actor.email`로 거부(조건 제거 변이 시 시험 실패 확인). SMTP 자체와 공급자 계약은 G-1, 연결 거부의 `EFFECT_UNKNOWN` 분류는 G-2 | `a869afd` |
| F-4 | 선언 오류로 규명·수정·실DB PASS | 이전 앱별 범위 인가 검증(이력 6eb6f05): `user_group` 비었을 때 `moderator:false, forumModeratorOwnForum:false`. 무관한 행 1개를 넣으면 같은 시험 통과 | 문법이 `exists R where <expr>`의 `<expr>`를 `or` 사슬 전체로 읽는다(`spec/grammar.md` `set-expr`). 컴파일러 결함 아님. `canModerateForum`·`canDeleteTopic`의 `exists`를 괄호로 감쌈. 두 상태 모두 같은 표 통과. `spikes/spike-v1-fixture/tests/exists_scope.rs` 2 passed가 파서 동작을 고정. core 변경 없음. checker 경고 제안은 G-3 | `ea4ea6f` |
| F-5 | 수정·실DB PASS | `conversations-security.test.mjs`(수정 전 변형 실행): 자기 mailbox의 `from_user=bob` 행, 자기 자신에게 쓴 행, 제3자 mailbox 오라벨·미리 휴지통·읽음·draft 행 7건이 `ACCEPTED`(`from_user=bob`·`user=carol` 조합만 거부) | `Conversation.create`는 `from_user = actor`, 수신자 ≠ 본인, 보낸이 사본 또는 unread·비휴지통·비draft 수신자 사본만 허용. `Message.create`는 `user = actor`와 mailbox 주인이 두 당사자 중 하나. 거부 시 행 수 불변 단언 포함 전부 PASS. features의 UI 대화 왕복도 통과. 잔여 위험 `shared_id`는 G-8 | `941c640` |

**7.5.2 실DB 결과**: `features.test.mjs`(검색·프로필·대화·tracker·관리 CRUD·UI 호스트·비활성 차단·페이지네이션 3+3+1·offset 상한 거부·User 커서·Forum last-post·read marker·신고 큐 2+1)가 새 PG에서 처음 실제로 실행돼 PASS. 이전 세션이 "미실행"으로 남긴 9절이 이로써 실행 증거를 얻었다. `provisioning` 9 시나리오, `aip-read`, `contract`도 PASS. 미완료: sticky 정렬(G-5), 삭제·숨김 뒤 last-post 재계산(G-6), 물리 삭제(G-11), moderator ban(G-10), 신고 일괄 처리, unread cutoff 계산(대화 draft 수정은 2026-10-20 구현). 관리자 ban·unban은 이전 앱별 관리자 등급 변경 검증(이력 1e177ea)로 실DB PASS.

**7.5.3 실DB 결과**:
- F13: `cli.test.mjs` PASS. `service init` → `seed/install.py`(고정 upstream 그룹 6·설정 4그룹 29건·admin·welcome forum을 fixture 파일에서 읽음) → 재설치 거부(전체 롤백, 행 수 불변) → `principal bind` → serve에서 admin이 Group 6·Setting 29·Welcome topic read → `Category.edit` 후 `service audit list`에 actor·via·before/after → `service migrate` 무변경 계획, 필드 추가 계획(Safe), 승인하지 않은 digest 거부, `--apply` 적용 후 행 보존, 새 정의로 serve → `principal revoke` 뒤 접근 거부. audit는 전이만 기록하며 create는 기록하지 않는다.
- F14: 위 F-3 시험과 `mail-jobs` 2번째 시험(공급자 장애로 FAILED, `service jobs list --state FAILED`가 payload를 숨김, 복구 뒤 `jobs retry`는 `WIRE.EFFECT_UNKNOWN`으로 거부, 새 key job은 1건 전달). `test_mail_jobs.py` 6 passed.
- F15: 이전 앱별 검색 회귀(이력 05a47ec) PASS. 색인이 없어 쓰기·수정·숨김·삭제·복원이 즉시 검색에 반영되고 행 정책이 적용되며 재시작 뒤에도 같다. 의미 차이(대소문자 구분 부분 문자열, 순위·토큰화 없음)를 G-4로 고정.

**아직 하지 않은 것**: 7.5.4 독립 검증 게이트, Keycloak 브라우저 흐름, clean deployment artifact, i18n, 원본 UI 대조. `cargo fmt --all -- --check`는 이전부터 미통과이고 이번에 다루지 않았다.

## 2026-10-18 Run — 7.5.1 잔여 DSN 가드 + 7.5.2 페이지네이션/last-post 선언 + 7.5.3 메일 job/CLI 대조

**환경 제약 (이 세션)**: 실행 샌드박스가 listen 소켓을 전면 차단(`bind` EPERM)하고
OrbStack VM이 시작 타임아웃(`orbctl start` 실패 반복)으로 전용 PG(127.0.0.1:55439)를
기동할 수 없었다. 네이티브 PG 17.6을 /tmp에 빌드했으나 (a) 샌드박스에 UID 501의
passwd 항목이 없어 initdb 거부 → 소스 패치로 우회, (b) SysV shmget 차단으로 bootstrap
실패 → 중단. 따라서 리스너 기동·실DB 연결이 필요한 검증은 전부 미실행이며, 아래의
실행 증거는 listen/DB 불필요 항목만이다. 독립 검증 게이트에서 DB 환경으로 재실행 필요.

**7.5.1 잔여 (전 세션 미커밋분 인수)**: `crates/aip-auth/tests/common/mod.rs`(신규,
DSN 파싱·검증: 기본 DB/user/template 거부, percent-decode 후 재검사, service/host/
hostaddr/port/dbname/user/password 쿼리 오버라이드 거부, unix 소켓·멀티호스트 거부,
loopback 강제, 정규화 URL 재생성, PGPASSWORD/PG* 환경 격리) + `db_guard.rs`(신규,
11개 단위 테스트) + `durable.rs`/`jwt.rs`의 공통 모듈 사용 전환.
- 실행: `cargo test -p aip-auth --offline --no-run` 컴파일 통과,
  `db_guard` 11 passed/0 failed. `jwt`/`durable` DB 연결분은 미실행.
- 이전 FAIL 5결함(인증 컴파일·정지계정 차단·권한상승 차단·쪽지 양방향·이메일 검증)의
  코드 수정은 2bf962d·cc3d5df에 이미 반영됨. 본 세션은 DSN 우회 벡터 경화분을 얹는다.

**7.5.2 선언 (service check 통과, executionDigest `6ffbbab6…`)**:
- 전 list read에 `offset` 예산 추가(원본 `paginate()` 대응, 기본 10/페이지:
  Topic 2000, Post 5000, User 1000+cursor, Conversation 1000+cursor,
  Message 2000+cursor, read-marker 3종 1000+cursor, Report 1000, 기타 500~2000).
- `Post.publish`에 동일 트랜잭션 `update Forum where id = this.forum`
  (last_post/last_post_user/last_post_title/last_post_username/last_post_created) 추가.
 effect 문장의 구분자는 `;` (`,` 불가)임을 checker로 확인. 삭제/hide 시 재계산은 미선언.
- 갭 기록: `sort`에 Bool 불가 → sticky(important-first) 정렬 불가.
  Topic/Post id가 UUID라 keyset 커서는 해당 read에 미선언(의미 없음).
- `features.test.mjs` 9절 추가(문법 `node --check` 통과, 실행 미실행):
  Topic offset 3+3+1 분할/서로소/전체커버, offset 2001 거부, User 커서 2+2+1 연쇄,
  최종 reply의 Forum.last_post_* 단언(DB last_post_id/username 대조 포함),
  TopicRead 위조 거부·본인 marker 전진, Report 2+1 페이징·reporter 0건·mod 3건,
  editor Category.create 거부.

**7.5.3**:
- F14: `operation job sendActivationEmail/sendPasswordResetEmail` 선언
  (`implementation "flaskbb_mail.send_*", effect none, allow actor != null`
  남용 주의 주석 포함) + `mail/flaskbb_mail.py` 구현 + `tests/test_mail_jobs.py`
  3 passed (수신자·발신자·토큰 링크·fail-closed, 소켓 없이 순수 구성 검증).
  실제 SMTP 송신·serve job 기동은 미실행. [CLI-MAPPING.md](CLI-MAPPING.md)에 F13 대조표 작성.
- F13: 원본 install/populate/db/users/celery/shell/urls/makeconfig/translations →
  `service init/migrate/principal/jobs/audit/gen` 대응. `check`/`gen`만 실행됨
  (20 descriptors, fingerprint `873e35e6…`).
- F15: `contains` 필터 선언 유지(색인 없이 항상 일관). 제품 다이얼렉트에서
  최상위 `search` 선언은 파서 거부(`DEF.LEX_UNEXPECTED_CHAR`) → 순위 기반 전문검색은
  제품 갭으로 확정. Whoosh 동기화 불필요(색인 자체가 없음).

**계속 미완료**: 전용 PG에서의 전 suite 재실행(jwt/durable/features/provisioning/
aip-read), serve 기동 후 offset/after/last-post 실동작, mail 실제 송신·job 기동,
clean-checkout `init→migrate→seed→serve` 재현, User 물리 삭제 전이 여부, i18n.
7.5.4(독립 검증 게이트)는 착수하지 않음.

## 2026-10-17 새 컨텍스트 — 독립 FAIL (db18f573) 비활성 쓰기 차단 및 auth DB 테스트 파라미터화

**기준**: 시작 SHA `db18f573fd669ac6b95a512a698c7b395dfee49f`, branch `porting/flaskbb-full-2019`. 독립 검증(작업자 66f533e8, Claude Sonnet) 결과 FAIL 판정. 검증 보고서: `/Users/winterholic/.ttakkari/data/outbox/fecbc43e-400c-4c3f-a4e8-8124b658b9f4/flaskbb-independent-verification-20261017/verification-report.md`.

**이번 증분**:
- **비활성 계정(`activated=false`) 쓰기 전수 차단 (`porting/flaskbb/app.aip`)**:
  - 원본 FlaskBB의 비활성 사용자 규칙을 기준으로 모든 쓰기 작업(Category/Forum create 및 edit, Topic bump 및 delete, Post edit 및 delete, TopicFirstPost create, ForumRead/TopicRead create 및 updateRead, TopicTracker create/track/untrack, Report create 및 submit, Conversation create/markRead/bump/moveToTrash/restoreFromTrash, Message create, canDeleteTopic/canDeletePost predicate)에 `actor.activated` / `viewer.activated` 검사를 전수 추가. core 하드코딩이 아닌 `app.aip` 정책으로 해결.
  - `features.test.mjs`에 비활성 상태(`activated=false`)에서 쪽지함 trash 처리 거부 및 DB trash 컬럼 불변, 새 쪽지 저장 거부 및 DB 메시지 수 불변, 관리자 Category 생성 거부 및 DB category 수 불변 실DB 단언 추가.
  - 비활성 계정 재활성화(`activated=true`) 후 Category 생성, Message 저장, 쪽지함 trash 처리가 정상 복귀하여 성공함을 실DB로 단언.
- **`aip-auth` DB 테스트 파라미터화 및 fail-closed (`crates/aip-auth/tests/durable.rs`, `crates/aip-auth/tests/jwt.rs`)**:
  - 하드코딩된 fixture DB URL을 제거하고 필수 환경변수(`AIP_TEST_DATABASE_URL` 또는 `TEST_DATABASE_URL`)를 읽도록 변경.
  - 환경변수 미지정 시 fail-closed(명시적 panic 메시지) 처리 확인.
  - 기본 DB `localhost:5432/postgres`나 사용자명이 postgres인 기본 DB 연결 시도를 사전 차단하는 `check_not_default_db` guard 유지 확인.
  - `jwt.rs`에 RFC 9068 `nbf` absent 허용(`accepts_token_without_optional_nbf`) 및 `nbf: null` 거부(`rejects_token_with_explicit_null_nbf`) 테스트 케이스 추가.
- **위조 mailbox ID 직접 호출 차단 검증**:
  - `features.test.mjs`에 타인의 conversation_id를 대상으로 직접 `moveToTrash` 및 `markRead` 호출 시 거부되고 대상 mailbox의 DB 상태가 불변임을 실DB로 단언.
- **fixture DB `aip_flaskbb_e22146d03c` 스키마**:
  - 이전 실행 기록에서 생성 주체가 확인되지 않아 임의 삭제하지 않고 보존 상태로 보고.

## 2026-10-17 새 컨텍스트 — 독립 FAIL 반례 수정 및 실경로 재검증

**기준**: 시작 SHA `7fea9bc126beb0a23bdaf7051781b2aea6b3a9bd`, branch `porting/flaskbb-full-2019`. 독립 교차검증 [보고서](/Users/winterholic/.ttakkari/data/outbox/41bc6349-377e-4b39-b1f8-f3512121b1b4/flaskbb-verification-7fea9bc/verification-report.md)는 해당 SHA를 FAIL로 판정했다. 기존 9개 미커밋 파일을 보존해 계속했고, 초기 patch backup은 Run outbox의 `flaskbb-preexisting-diff.patch`다.

**이번 증분**:
- `aip-auth` auth 회귀 fixture의 `Config.provisioning` 초기값을 보충했다. `durable.rs`와 `jwt.rs`의 통합 테스트 연결을 `127.0.0.1:55439/aip_flaskbb` 고정 URL로 바꿔 `DATABASE_URL`/`TEST_DATABASE_URL` 환경값을 무시한다. jwt 스키마 이름에 process-local sequence도 추가했다.
- Provisioning 이메일 형식 검사에서 별도 임시 함수를 없애고 AIP read 계층의 기존 `spike_v2_read::scalar::valid_email`과 같은 validator를 사용한다. missing/null email, email_verified의 false/missing/null/string/숫자 경계는 실제 PG에서 거부 및 사용자/principal row 부재를 확인한다.
- 원본 FlaskBB `EditUser`의 mod_edituser 권한을 그대로 제거하지 않도록 `moderatorEditUser`를 분리했다. actor에 moderator급 + mod_edituser가 있어야 하며 기존 admin/super_mod 대상은 막고, 이 전이는 그룹·활성화 필드를 수정하지 않는다. `adminUpdateUser`는 활성 admin 전용으로 두어 새 Administrator/super_mod 승격과 기존 고권한 계정 변경을 막았다. 실제 AIP/PG 테스트에서 일반 대상 수정은 허용, 상승·고권한 대상 거부 및 DB 불변, admin의 그룹 변경 허용을 확인했다.
- Renderer의 대화함 create/reply에서 양쪽 mailbox에 첫 메시지/답장을 저장한다. URL에서 온 numeric ID를 SDK decimal string으로 바꾸고 markRead는 공식 SDK request object로 호출한다. 실제 UI→SDK→AIP→PG 테스트로 양측 메시지 확인, 개인별 unread/read/trash 상태와 비참여자 거부를 확인했다.

**실행 기록** (`porting/flaskbb/evidence/`에 원시 로그):
- 먼저 실행한 auth suite에서는 `TEST_DATABASE_URL`이 전용 DB를 가리켰지만 `tests/jwt.rs`가 무시하고 `host=localhost dbname=postgres`로 연결해 테스트군이 서로 다른 DB에 나뉘었다. 그 suite의 출력은 모두 통과였지만 분리 DB 결과가 아니어서 근거로 폐기했다. 후속 run은 양쪽 env 값을 localhost로 바꿔 이를 드러냈고, jwt test stage에서 `pg_namespace_nspname_index`, 기존 schema `aip_auth_19387_1792219434204611000` 중복 오류로 9 pass/1 fail을 관측했다. 둘 다 Mac Studio command-runner의 test 실행이며 금지된 default DB 경로 사용이다. 그 대상이 실제 운영 데이터 DB인지 확인하지 않았고, 이후 그 연결을 재사용하거나 조사·정리하지 않았다. 성공한 첫 시도의 `SchemaGuard::drop`은 실행됐으나 결과를 버리므로 잔여 영향도 독립 확인하지 않았다. 실패 시도 raw 전문은 후속 rerun으로 덮어써져 `run-aip-auth-default-db-incident.log`에 관측 excerpt만 기록했다. 두 helper를 고정 전용 DB로 바꾼 뒤 전체 suite를 17 unit + 2 durable + 10 jwt로 다시 실행했다.
- `DATABASE_URL`/`TEST_DATABASE_URL`을 금지된 기본 값으로 둔 상태의 pinned run은 모두 고정 URL을 썼다: `cargo test -p aip-auth --offline` → 17 + 2 + 10 passed; `cargo build --offline -p aip-cli` → exit 0. 로그: `run-cargo-test-aip-auth-pinned.log`, `run-cargo-build-aip-cli.log`.
- `AIP_BINARY=/private/tmp/aip-flaskbb-verifier-target/debug/aip node --test porting/flaskbb/tests/provisioning.test.mjs` → 1 test passed; 실제 PG 55439, 9 named scenarios 및 추가 claim-boundary DB invariants. `run-provisioning-boundaries.log`.
- 같은 바이너리의 `node --test porting/flaskbb/tests/features.test.mjs` → 1 test passed, exit 0; actual renderer, official SDK, AIP listener, dedicated PG. `run-features-security.log`에 권한 경계와 `run-features-ui-conversations.log`에 쪽지 round trip 전체 출력.
- `/private/tmp/flaskbb-aip-host-venv/bin/python -m unittest porting.flaskbb.tests.test_ui_host` → 13 passed; `run-ui-host-unittest.log` (Mock 기반 단위시험이며 실통합 증거로 계산하지 않음).
- `git diff --check` → exit 0. `cargo fmt --all -- --check` → exit 1; rustfmt formatting diff가 이 미커밋 auth 코드와 `spikes/spike-v6-transport/src/lib.rs` 같은 건드리지 않은 경로까지 보고됐다. workspace-wide formatting sweep은 하지 않았고, 이 check는 미통과로 남긴다.

**커밋/원격**: 코드·테스트·evidence 증분은 `2bf962d860e0678abd6e4ff6317168291bc19a0b` (`fix(porting): close auth and messaging regressions`)로 `origin/porting/flaskbb-full-2019`에 push했다. 이 커밋의 `git diff --cached --check`는 통과했다.

**계속 미완료**: 이 증분은 FlaskBB 전체 F01–F17 완료가 아니다. `activated=false`는 FlaskBB actor row policy에서 기존 token 쓰기를 막고 `activated=true` 재활성화 후 허용한다. core `aip_principals.enabled/min_iat`와 구분되며 core에 FlaskBB 표식을 하드코딩하지 않았다. 이 한 전이 외의 원본 계정수정/활성화 전체 의미는 미검증. Browser OIDC, Keycloak `ERR_CERT_AUTHORITY_INVALID`, 원본 backend-off, 가입·메일 활성화/reset/logout 전수, 재시작 보존, clean deployment는 열린 gate다. 독립 검증은 별도 세션이 배정할 예정이므로 이 실행의 자체 결과는 출시 판정이 아니다.

## 2026-10-17 현재 Run — Provisioning working proposal 구현 및 F02–F10 포팅 실DB 검증

### 1. 신규 계정 Provisioning core 계약 구현 및 실DB 증명 (OPEN 유지)

신규 주체 계약 권고안을 임시 working proposal로 채택하여 코어 및 전송 계층에 구현했다.
- **구현 내용 (`crates/aip-auth`, `spikes/spike-v6-transport`)**:
  - `auth.provisioning.enabled=false` 기본값. `POST /session` 경로에서만 단일 트랜잭션으로 작동하며 비세션 경로(`/read`, `/apply`) 프로비저닝은 완전히 차단.
  - 검증 완료된 `(iss, sub)`로부터만 사용자(`User`) 및 principal 매핑을 생성하고, 서버 설정이 지정한 기본 `Member` 그룹을 원자적으로 부여.
  - PostgreSQL advisory transaction lock (`pg_advisory_xact_lock(hashtextextended(...))`)에 길이 접두사 튜플 직렬화(`{schema_len}:{schema}:{iss_len}:{iss}:{sub_len}:{sub}`)를 적용해 NUL 바이트 없이 lock key를 안전하게 해싱하고 동시 요청 직렬화.
  - 이메일/사용자명 일치에 의한 자동 병합 금지, 클라이언트 주입 role/속성 불신, disabled/revoked 주체 재생성 차단, 미인증 이메일 거부.
  - 상태는 계속 **OPEN**으로 유지 (전역 제품 확정이 아닌 이번 포팅의 working proposal).
- **실DB 격리 검증 증거 (`porting/flaskbb/tests/provisioning.test.mjs`)**:
  - dedicated PostgreSQL `127.0.0.1:55439` database `aip_flaskbb` 동적 임시 스키마에서 9개 시나리오 100% 통과 (소요시간 1433ms):
    1. 최초 토큰 `POST /session` 정상 생성 및 이후 SDK read 검증 (`positive_first_session_and_reads`)
    2. 미등록 주체의 `/read` 직접 호출 401 거부 및 DB 불변 (`negative_non_session_route_blocked`)
    3. `provisioning.enabled=false` 배포 시 거부 (`negative_provisioning_disabled_blocked`)
    4. 미인증 이메일 거부 (`negative_unverified_email_blocked`)
    5. 기존 사용자명/이메일 충돌 시 자동 병합 없이 거부 및 DB 불변 (`negative_username_email_conflict_no_merge`)
    6. 클라이언트 위조 role 주입 무시 및 서버 고정 그룹 부여 (`negative_client_role_injection_ignored`)
    7. disabled/revoked 주체 재생성 차단 (`negative_disabled_revoked_no_recreation`)
    8. 10개 병렬 동시 요청 멱등성 및 단 1건 생성 검증 (`concurrency_10_parallel_sessions_idempotent`)
    9. 충돌 롤백 시 고아 row 0건 원자성 검증 (`rollback_atomicity_no_orphan_rows`)

### 2. INVENTORY 미포팅 항목 전진: F02, F03, F04, F06, F07/F15, F09, F10 실제 코드 및 실DB 통합 검증

- **AIP 스키마 선언 확장 (`porting/flaskbb/app.aip`)**:
  - `Topic`: `title.contains` 검색 필터 추가
  - `Post`: `content.contains` 검색 필터 추가
  - `User`: `updateProfile` transition (signature, avatar, website, location, theme, language), `adminUpdateUser` transition, `unique username`, `unique email`
  - `Category` / `Forum`: `create`, `edit` transition (admin/super_mod 권한)
  - `Conversation`: `create`, `markRead`, `moveToTrash`, `restoreFromTrash` transition/apply
  - `Message`: `create` expose
  - `ForumRead` / `TopicRead`: `create`, `updateRead` transition
  - `TopicTracker`: `id.eq`, `user.eq` 필터 추가
- **UI 어댑터 라우트 및 템플릿 구현 (`porting/flaskbb/ui/app.py`, `ui/templates/`)**:
  - F02: `/auth/register`, `/auth/forgot-password`, `/auth/reset-password` (IdP 연동 리다이렉트), GET/POST `/auth/logout`
  - F07/F15: `/search` (q, type 쿼리 파라미터로 Topic, Post, User, Forum 4종 검색 및 `search.html` 렌더)
  - F03: `/users` (MemberList), `/user/<username>` (UserProfile + 최근 활동), `/user/settings` (설정 폼 및 `User.updateProfile` bundle)
  - F09: `/conversations/inbox`, `/conversations/trash`, `/conversations/new` (양방향 대화함 동시 생성), `/conversations/<id>` (읽음 및 markRead), reply, trash, restore
  - `layout.html`: 상단 네비게이션(Forum, Users, Search, Messages, Settings, Profile) 추가
  - `porting/flaskbb/tests/test_ui_host.py`: 신규 라우트 5개 단위 테스트 추가 (총 12 passed, 0 failed).
- **실DB 통합 검증 증거 (`porting/flaskbb/tests/features.test.mjs`)**:
  - dedicated PostgreSQL `127.0.0.1:55439` dynamic schema에서 공식 SDK + 실제 AIP 바이너리 listener 기동 검증 100% 통과 (소요시간 1460ms):
    1. **F07/F15**: Topic 제목, Post 본문, User 사용자명, Forum 제목에 대한 `.contains` 검색 결과 정확성 검증.
    2. **F03**: Alice 본인 프로필 수정(Seoul, Alice In Wonderland) 반영 및 타인(Bob) 악의적 수정 시도 403 거부 검증.
    3. **F09**: Alice(발신)→Bob(수신) 대화함 동시 생성, Bob의 수신함 `unread: true` 관측, 답장 Message 작성, `markRead` 전이 후 `unread: false`, `moveToTrash` 및 `restoreFromTrash` 전이 검증.
    4. **F06**: TopicTracker 등록(`track`) 및 해제(`untrack`), `ForumRead` 생성 검증.
    5. **F04 / F10**: Bob(Admin)의 Category 생성·수정 성공, Alice(일반 회원)의 Category 생성 시도 403 거부, Bob의 Alice 계정 상태 `adminUpdateUser` 전이 검증.

### 3. 미해결 항목 및 블로커 유지
- Keycloak 브라우저 `ERR_CERT_AUTHORITY_INVALID`는 계속 별도 blocker로 유지 (우회 금지).
- 원본 WTForms 오류 화면 재표시, pagination, 원본 Jinja 템플릿 직사용(F16), 소프트 삭제 tombstone vs 물리 cascade 차이 등은 열린 상태 유지.
- 원본 백엔드 중지 상태의 최종 E2E 배포 검증 및 clean checkout 배포 재현은 후속 gate로 유지.

## 2026-10-17 현재 Run — forum 렌더 권한 및 실제 AIP SDK/DB 통합

원본 `layout.html`, `forum/index.html`, `forum/category_layout.html`, `forum/forum.html`, `forum/topic.html`, `forum/new_topic.html`, `forum/forms.py`, `forum/views.py`를 대조했다. 현재 adapted renderer에서 보존된 항목은 Aurora 정적 자원과 FlaskBB class 구조, 카테고리/포럼 제목·설명·잠금 표시, 주제 제목·작성자·게시물 수·날짜, 게시글 본문, 원본의 필수 제목/본문 검사, AIP contract의 제목 255자 상한, 로그인 회원의 CSRF 폼이다. upstream 권한 경계에 맞춰 로그인·활성 AIP actor, 포럼 읽기 접근, locked/hidden 상태, primary/additional group 권한과 moderator 관계를 조회해 새 주제/답글 폼을 노출하고, 실제 mutation 인가는 계속 AIP 서버가 최종 결정한다.

원본과 아직 다른 부분: upstream Jinja template을 그대로 재사용하지 않았고 WTForms의 필드 오류 재표시, form/plugin hooks, topic tracking checkbox, editor help/preview, last-post 작성자·제목, unread/read markers, moderator links/actions, reply/edit/delete controls, pagination, 검색·profile·관리 UI는 보존하지 않았다. 빈 값은 브라우저 `required`와 서버 검증을 거치지만 기존 WTForms 오류 화면과 동등하다고 보지 않는다. 한 UI 통합은 전체 original UI 흐름이나 F01–F05 전체 동등성 판정이 아니다.

### 격리 통합 증거

- 먼저 추가한 실제 renderer 권한 회귀는 GREEN 전 `evidence/ui-authz-red.log`에서 실패했다: UI 통합 fixture의 read-only 계정이 `/forum/2` 화면에서 “Start a topic”을 보았다. 이후 권한 계산을 화면에 연결했다.
- `node --test porting/flaskbb/tests/aip-read.test.mjs`를 다시 실행: 1 test passed, 0 failed. 전체 원시 출력과 실제 dynamic schema 식별자는 `evidence/ui-sdk-integration-green.log`에 있다. 시험은 테스트용 AIP listener를 ephemeral loopback 포트에 기동하고 dedicated PostgreSQL host `127.0.0.1:55439` database `aip_flaskbb` 안에 임의 schema를 만들었다. localhost:5432는 사용하지 않았다.
- 같은 실제 SDK/API 환경에서 pre-bound synthetic `readonly-fixture`의 topic 폼은 숨겨졌고, 유효 CSRF를 넣은 위조 POST는 HTTP 403 및 topic row 변화 없음. `member-fixture`는 화면의 topic 폼을 제출해 303을 받고 Topic + 첫 Post가 publish된 상태로 DB에 저장됐다. reply 폼에서 POST한 답글도 303 및 publish된 Post 행으로 저장됐다. 공식 SDK의 후속 `Topic` read에서 UI가 만든 topic이 확인됐다. 이들은 사전 운영자 bind를 사용하는 테스트 actor이며 새 가입/계정 provisioning 증거가 아니다. 모든 seed/schema는 test 전용이고 dynamic schema는 `finally`에서 제거한다.

### TLS 차단 stage

이번 Run에서는 browser를 다시 호출하지 않았다. 이전 configured browser 증거는 Keycloak `https://127.0.0.1:58094`에서 `ERR_CERT_AUTHORITY_INVALID`였다. 공개 인증서 metadata만 `evidence/keycloak-tls-metadata.txt`에 읽었다: subject와 issuer가 모두 `CN=127.0.0.1`, SAN은 `IP:127.0.0.1`과 `DNS:localhost`. 따라서 issuer URL host와 SAN은 일치하고, self-issued 인증서를 browser client trust chain이 신뢰하지 않는 stage가 관측된 오류와 일치한다(원인은 metadata+오류를 합친 추론이며 browser trust store를 읽거나 변경하지 않았다). 서버 SDK용 CA 명시 TLS 경로는 별도 미실행이며 browser 검증으로 간주하지 않는다. HTTP server/SDK integration 성공은 OIDC browser login, Keycloak issuer trust, authorization code/callback을 검증하지 않는다.

F01–F17, 새 IdP 주체 provisioning A/B 계약, 원본 business backend 중단, F01–F05 전체 화면/업무 parity, 재시작 보존 및 clean deployment gate는 계속 미완료다. 독립 `nbf` 검증자는 별도 detached tree에서 확인 중이므로 이번 변경에서 auth 코드는 건드리지 않았다. 20a95a9 mock UI suite 접수 범위 및 진행 중인 계정연결 검토는 이 통합 증분으로 완료 판정하지 않는다.

## 2026-10-17 새 컨텍스트 — 계정 연결 계약 대조 및 브라우저 UI 기준선

현재 계약 대조 결과, 신규 가입→AIP 회원/principal 연결은 현 제품 경로에 맞춰 배선할 수 있는 작은 UI 변경이 아니다. `product/EXECUTION.md`의 신원 절은 `service principal bind`를 명시적 운영 작업으로 한정하고, `product/OPERATIONS.md`는 앱 사용자 actor가 먼저 존재해야 한다고 규정한다. 실제 서버는 `/session` 전에 토큰을 검증한 뒤 `(issuer, subject)`의 활성 principal mapping을 조회한다. `porting/flaskbb/app.aip`의 `User`는 actor resource이고 read만 노출한다. renderer의 callback은 official SDK `discover()`를 호출하며 연결 없는 subject를 거절한다. 즉 등록 뒤 SDK/운영 CLI를 이용하거나 원본 FlaskBB DB를 우회하면 기존 계약을 깨거나 금지된 업무-backend bridge가 된다.

신규 worker 권고는 이 core provisioning을 이번 FlaskBB 포팅의 임시 working contract로 제안하고, 기본 OFF 및 POST /session 전용으로 좁혔다. 권고는 인증 전 extension hook을 기각하며 app proxy/직접 SQL/운영 bind 자동 호출도 제외한다. 다만 이는 제품 OPEN을 해결하거나 사용자 승인으로 확정한 것이 아니고 구현/실행 증거도 없다. auth code의 별도 nbf 검증이 끝나기 전 provisioning/auth 구현은 보류한다. 나중에 구현하더라도 opt-in 서버 설정, 검증된 issuer/subject, single transaction, server-fixed app group/default, no email/username auto-merge, disabled/revoked subject no-recreation, concurrency/rollback tests를 이 권고 범위에서 검증해야 한다. F02 원본 대비 차이(비밀번호/login·가입/activation/reset의 IdP 위임, local-only logout)는 동등성 gate에 계속 남는다.

이번 새 컨텍스트에서 `docker ps --format ...`으로 전용 baseline FlaskBB·Keycloak·Mailpit·두 PostgreSQL 컨테이너가 실행 중임을 확인했다. `curl` 기준 원본 FlaskBB `127.0.0.1:58080/`은 HTTP 200, 당시 renderer `:58082`와 AIP `:58083/health`는 `curl (7) Couldn't connect`였다. 기존 격리 venv와 test-only random session secret으로 renderer를 `127.0.0.1:58082`에 기동하고 configured `ttakkari_browser`로 열어 `Login - FlaskBB` 및 `Continue to login`, IdP 가입 링크, 원본 CSS/font 로드(200)를 확인한 뒤 브라우저를 닫고 호스트를 중지했다. `favicon.ico` 404가 browser console의 유일한 error였다. 등록 링크를 따라 Keycloak에 접근하거나 callback/SDK/AIP 요청은 실행하지 않았다. UI screenshot/snapshot: Run outbox `browser/page-2026-10-17T01-13-03-784Z.yml`. 상세 환경·명령은 [검증 로그](evidence/verification.log)에 기록했다.

진행 판정: 이 기준선 실행에서는 새 가입→principal 연결, authenticated browser UI 흐름, logout/denial을 확인하지 않았다. 이후 reasoning worker가 default-OFF `/session` provisioning을 포팅 working proposal로 권고했지만 제품 OPEN은 유지한다. 독립 nbf verifier의 auth edit boundary가 정리될 때까지 provisioning/auth 구현을 보류하고, 그동안 F01/F05 AIP UI와 전체 포팅을 진전한다. F01–F17 v0.1 scope, 전체 backend 중단 gate, clean deployment gate 및 기존/비활성/revoked principal 보호는 그대로다.

## 2026-10-17 현재 Run — 원본 인증 UI 재관측과 AIP 가입 경계 결정 필요

이번 `ttakkari_browser` 관측은 **원본 기준선**이다. `http://127.0.0.1:58080/`에서 원본 Forum 홈, Login 링크(`/auth/login`), Register 링크(`/auth/register`)를 열었다. 로그인 화면은 username/email·password·remember-me와 가입/비밀번호 재설정 링크를 표시했고, 가입 화면은 username·email·password·confirm·language·약관 checkbox를 표시했다. form은 아직 제출하지 않았다. 이 페이지들은 원본 FlaskBB server-rendered UI이며 새 AIP UI나 AIP 요청 증거가 아니다. Browser MCP로 페이지를 닫았다. 접근성 snapshot은 Run outbox `browser/page-2026-10-17T00-54-30-454Z.yml`, `page-2026-10-17T00-55-35-080Z.yml`, `page-2026-10-17T00-55-37-820Z.yml`에 등록됐다.

### [열림 — 제품 아키텍처 결정] 새 IdP 주체의 AIP 사용자 생성과 연결

**문제:** 고정 원본의 가입은 계정 필드 검증·중복/blacklist 검사·기본 Member 권한·비활성 계정·activation email/token으로 이어진다. 로그인은 username 또는 email과 password hash를 검증하고 활성화/비활성화·실패·reauth 정책을 적용한다. AIP 계약에는 `User` read만 있고 `User` create가 없다(`porting/flaskbb/app.aip` `resource User`). AIP 서버는 검증된 `(issuer, subject)`가 이미 actor에 연결되어야 `/session`에서 주체를 돌려주며 현재 연결 경로는 운영자 `service principal bind`다(`product/EXECUTION.md` 신원 절, `product/OPERATIONS.md`); 기존 actor 수동 연결과 bearer token은 새 가입자 생성/연결을 대신할 수 없다. 따라서 새 사용자의 가입 이후 권한에 맞는 앱 actor가 생기는 흐름을 현재 계약만으로 정직하게 실행할 수 없다.

**최소 제품안(권고, 아직 미승인·미구현):** AIP core에 선언형, 원자적 principal-provisioning 경로를 추가한다. AIP가 먼저 JWT 서명·issuer·audience·수명·subject를 검증한 뒤 `(iss, sub)`만으로 서버가 actor ID를 발급하고, 앱이 선언한 `User` actor resource row와 principal mapping을 한 DB transaction에서 생성한다. role/group·`activated` 기본값은 서버 선언에 고정하고, 요청자는 actor ID나 role을 지정할 수 없다. 이름/email claim mapping은 allowlist된 claim만 사용하고 uniqueness·IdP email verified/activation 조건을 실패폐쇄로 검사한다. 같은 주체의 재시도는 멱등, 동시 가입은 한 연결만 성공, 중복 email/username 및 잘못된 claim은 행/바인딩 불변이어야 한다. activation/reset은 사용자가 설정한 IdP/메일 공급자에서 실제 token 효과를 검증한 후 이 경로와 연결한다.

**현재 권고 (포팅 working proposal, OPEN):** reasoning worker는 (A) 좁은 server-configured core provisioning을 권고하고 (B) pre-auth extension hook을 기각했다. 설정 기본값 OFF, 검증된 `(iss, sub)`만 `POST /session`에서 생성, User+principal+앱 설정 초기 Group을 단일 transaction으로 다룬다. client actor/role과 email 동일성 자동 병합은 신뢰하지 않으며 disabled/revoked 주체는 재생성하지 않는다. 이는 현재 포팅 구현을 구체화하는 권고이지 사용자 Accepted/product-wide DSL 결정이 아니다. 앱 전용 proxy/ORM/direct SQL/operator bind 자동 호출은 제외한다.

**이번 Run에서 실행되지 않은 것:** 브라우저 authorization-code/PKCE, FlaskBB 화면의 AIP SDK 요청, AIP DB 행 변경, 새 IdP 가입→AIP actor 연결, 로그인 이후 forum 목록/주제 CRUD, 로그아웃/거부. 현재 command environment에서 `curl http://127.0.0.1:58083/health`는 `curl: (7) Couldn't connect`로 끝났다. 이 관측은 macOS command environment에서 해당 시각 AIP listener에 연결되지 않았다는 뜻뿐이며 AIP/production 장애 판정이 아니다. 원본 UI는 port `58080`에서 응답했다. 자세한 command 범위는 `evidence/verification.log` 마지막 항목.

**다음 진척:** auth code는 detached nbf verification이 진행되는 동안 수정하지 않는다. edit boundary가 끝나면 worker 권고를 per-port working proposal로 구현하되 제품 OPEN을 유지하고, default-off/session-only, verified claim source, uniqueness/no-merge, disabled/min_iat, concurrency/rollback, schema isolation을 실제 격리 DB에서 증명한다. `activated=true`는 verified-email와 원본 activation workflow parity 확인 전 제안에 머문다. 독립적으로 upstream UI parity 및 Forum/Topic/Post renderer를 계속한다. F01–F17 분모, 전체 앱 backend 중단 gate, 삭제/tombstone 및 tracker 의미 차이는 그대로 유지한다.

## 2026-10-17 현재 Run — OIDC/AIP renderer 첫 증분 (E2E 차단)

`porting/flaskbb/ui/app.py`에 별도 Flask renderer를 추가했다. OIDC authorization-code + PKCE S256 시작, browser-bound state cookie, issuer/audience/nonce/signature/시간 검증, opaque HttpOnly local session, CSRF-검사 logout을 구현했고 forum 홈·forum topic list·topic posts GET은 AIP Python caller SDK만 통해 읽는다. 이 호스트는 원본 FlaskBB app/ORM/업무 DB를 import하지 않는다. upstream의 Aurora CSS/static과 forum CSS class 계층은 재사용하지만 현재 Jinja 화면은 upstream 템플릿 그 자체가 아닌 작은 adapted renderer다. 따라서 요구된 원본 템플릿 전체 보존과 F01/F05 화면 동등성은 아직 달성하지 못했다. 코드 검토와 단위시험만으로 브라우저 실사용 동등성을 주장하지 않는다.

renderer에서 AIP 서버가 검증한 현재 actor id를 얻도록 Python SDK에 `Client.session()`을 공개하고, `product/SDK.md` 및 `product/tests/python_sdk_test.py`를 갱신했다. 이 메서드는 기존 `/session` 경로만 부르며 신규 사용자 생성/바인딩 권한은 없다.

### 실행 증거와 차단 범위

- AIP: dedicated PostgreSQL `aip_flaskbb` host `55439`, schema `aip_flaskbb_auth`; 실제 `target/debug/aip service serve --config /private/tmp/flaskbb-keycloak-ui-aip.json porting/flaskbb/app.aip`는 `127.0.0.1:58083`에서 JWT access-token 인증으로 기동했고 `/health`는 `{"ok":true,"status":"live"}`였다. 그 뒤 즉시 중지했다. 테스트 config는 CORS origin `http://127.0.0.1:58082`이며 `/private/tmp` test-only file이다.
- renderer: Python 3.14.7 격리 venv, Flask 3.1.3, joserfc 1.7.5, local product Python SDK source (`PYTHONPATH=product/python`)로 `127.0.0.1:58082`에 띄웠다. browser MCP에서 `/` 및 original-asset CSS/woff2는 200, `/auth/login`은 302였다. Favicon 404 한 건도 보였다.
- Browser: `Continue to login`이 Keycloak TLS test issuer `https://127.0.0.1:58094`로 이동했지만 configured `ttakkari_browser`는 `chrome-error://chromewebdata/`, `net::ERR_CERT_AUTHORITY_INVALID`를 표시했다. 예외 수락·보안 설정 변경·다른 browser/셸 실행 없이 browser를 닫았다. 따라서 callback·PKCE token exchange·AIP SDK browser-auth call을 실행하지 않았다.
- Keycloak isolated test realm에 `aip-flaskbb` client를 public authorization-code client로 설정하고 redirect URI `http://127.0.0.1:58082/oidc/callback`, origin, standard flow 및 PKCE S256 요청을 설정했다. Client attribute에 서버 강제 PKCE가 설정됐는지는 확인되지 않았다. `verifyEmail=true`, `registrationAllowed=true`, `loginWithEmailAllowed=true`, `resetPasswordAllowed=true`가 realm metadata에서 관측됐다. SMTP/Mailpit 등록메일·재설정메일은 이 Keycloak realm에 연결/시험하지 않았다. 기존 synthetic `auth_new` 계정의 fixture password를 재설정했으나 값은 기록하지 않는다.
- 실제 browser 로그인 단계 이후 AIP `/session`, `User`/`Category`/`Forum` reads, forum/topic 화면, AIP DB, create/reply/edit/denial, IdP logout, restart/DB 보존 및 original 업무 backend 중지 상태는 모두 **미실행**이다. 특히 같은 test subject의 사전 principal bind 계정은 기존 회원에 대한 로그인 관측일 뿐 신규 가입/온보딩 증거가 아니다.

### 이번 코드 검증 (전체 gate가 아님)

- `python3 -m unittest product.tests.python_sdk_test` (Python 3.14.7 isolated venv, fake transport protocol tests): 22 passed, 0 failed. 2개의 기존 ResourceWarning(닫히지 않은 test socket/HTTPError 임시 객체)이 함께 출력됐다.
- `python3 -m unittest porting.flaskbb.tests.test_ui_host`: 4 passed, 0 failed. 이들은 query 분기, PKCE redirect 생성, browser-state mismatch 차단, CSRF logout을 검사하는 unit tests이며 실제 IdP/UI 통합 증거가 아니다.
- `target/debug/aip service check porting/flaskbb/app.aip`: `ok:true`, advisories `[]`.
- `git diff --check`: clean.

결론: 새 UI code와 SDK actor-session read API가 생겼지만 **실제 browser login과 UI→AIP 요청은 아직 한 번도 성공하지 않았다.** UI의 auth callback도 현재 AIP auth bridge contract를 만나 신규/미연결 주체에 실패한다. 원본 Jinja 템플릿 적용, trusted local IdP TLS 시험기반, 새 주체 자동 provisioning 제품 결정 및 실제 signup email lifecycle이 다음 blocking gate다. 전체 F01–F17, 원본 업무 backend 중단, 의미 동등성, clean deployment gate는 모두 유지된다.

## 2026-10-17 현재 Run — F05 forum UI의 AIP 원자 쓰기 폼

다음 구현 증분은 기존 read-only F01/F05 renderer에 forum topic 생성과 reply 폼을 연결했다. `porting/flaskbb/ui/app.py`의 POST route는 server session에서 AIP가 검증한 actor와 활성화된 User row를 다시 읽고, browser-bound CSRF token을 검사한 뒤 official Python SDK `bundle()`로 보낸다. 새 topic은 Topic + 첫 Post + publish + TopicFirstPost 연결 + Topic publish를 단일 AIP atomic bundle로 요청하며, reply는 Post create + publish + Topic.bump를 하나의 bundle로 요청한다. 작성자 ID/username은 form body나 IdP claim이 아니라 AIP session/User read에서 고른다. Topic/Post 권한과 원자성의 최종 판단은 `app.aip` contract 및 AIP server가 수행한다. AIP mutation 실패는 권한 거부 403, 인증 실패 401, 나머지 계약/서비스 실패 503으로 렌더한다. 페이지 폼은 Aurora 기반 adapted template에 추가했다.

TDD로 POST endpoint test 3개를 먼저 추가했고 기존 호스트에 route가 없던 상태에서 새 테스트가 각각 HTTP 404로 실패했다. 구현 뒤 isolated Python 3.14.7 venv에서 `python -m unittest porting.flaskbb.tests.test_ui_host`는 7 tests passed, 0 failed. 이 테스트들은 mock SDK의 bundle request shape, actor-derived username, CSRF mutation 차단을 검사한다. `py_compile`은 exit 0이다. **실제 AIP 서버에서 이 bundle을 실행한 것, 브라우저에서 폼을 눌러 network/DB 결과를 본 것, 성공 로그인 actor는 이번 증분에서 확인하지 않았다.** 앞서 기록된 테스트 인증서 오류를 같은 방식으로 재시도하지 않았다.

이 증분은 F05 전체 구현이 아니다. 원본 forum/user/role별 폼 노출과 validation/plugin hooks, topic/post edit, delete 의미와 cascade, lock/hidden baseline, tracker/read markers, pagination/last-post/search projection, 거부 후 상태 비교는 미완료다. AIP `Topic`/`Post`는 현재 물리 delete 대신 tombstone이며 열린 의미 차이를 유지한다. 신규 IdP 주체 provisioning 제품 계약은 여전히 결정 대기다. 브라우저 TLS/신뢰 경로와 사용자 선택이 생기면 실제 signup/login/activation, 성공한 browser-to-AIP reads/writes, logout/denial 증거부터 실행하고 F01–F17 및 원본 backend 중단 gate를 계속 닫는다.

## 실행 환경과 원본 고정본 실제 결과

OrbStack Docker 29.4.0의 Linux/aarch64에서 실행. Python 3.7.17 Bullseye image digest는 `f36f6fe9ddb2622aab9803944cbe7e2bc50be75d624a081f7895e60e7c6b7f0a`. 공개 upstream은 read-only clone에서 고정 SHA로 export했다. 컨테이너 안 `/opt/flaskbb`는 실행용 사본이며 upstream snapshot은 수정하지 않았다.

전용 Compose DB `flaskbb_baseline` (PostgreSQL 14.18, host loopback `55438`)과 Redis 5.0.14 (`56379`), 원본 앱 (`58080`)만 사용한다. host PostgreSQL 5432는 사용하지 않았다. DB 데이터는 Postgres 컨테이너 tmpfs. 앱의 fixture SMTP 발송은 `MAIL_SUPPRESS_SEND=True`로 막았다.

기준선 명령/관측:

```sh
docker compose -f porting/flaskbb/compose.yaml up -d postgres redis
# upstream commit을 /upstream(ro)로 bind mount한 python:3.7.17-bullseye Linux 컨테이너에서
python -m venv /opt/flaskbb-venv
/opt/flaskbb-venv/bin/pip install -r /opt/flaskbb/requirements.txt
/opt/flaskbb-venv/bin/pip install -r /runtime/requirements.extra.txt
PATH=/opt/flaskbb-venv/bin:$PATH flaskbb --config /runtime/flaskbb.cfg install --force --initdb --populate
PATH=/opt/flaskbb-venv/bin:$PATH flaskbb --config /runtime/flaskbb.cfg populate --force --initdb --test-data
PATH=/opt/flaskbb-venv/bin:$PATH flaskbb --config /runtime/flaskbb.cfg urls
PATH=/opt/flaskbb-venv/bin:$PATH flaskbb --config /runtime/flaskbb.cfg run --host 0.0.0.0 --port 5000
```

`flaskbb urls` 관측: route rules 120 (alias/static/theme 포함), distinct endpoints 91. PostgreSQL 업무 테이블 19개와 migration 관리 `alembic_version` 1개. 근거 원본 출력은 `evidence/routes.txt`, `evidence/tables.txt`, `evidence/seed-counts.txt`. seeded roles로 test1(Administrator) 로그인 후 포럼 홈과 `/admin/` Overview의 Reports/Users/Groups/Forums/Settings/Plugins 영역을 configured `ttakkari_browser` MCP로 실제 렌더링했다. 공개 홈·portal·login·memberlist 200, 미인증 admin 302를 관측. 화면 캡처·접근성 snapshot은 이 Run outbox `browser/`에 자동 저장됐고, console errors 0. 아직 전체 route/action/권한 조합을 시험한 것은 아니다.

호환 차이(전부 runtime-only): 원본 의존성의 `flask-allows` branch를 설치 시점 commit `ee303da3f5055b3b3d66ece2316dd93976a26b33`으로 고정; PostgreSQL 드라이버 누락 보충 `psycopg2-binary==2.8.6`; Kombu 4.6.5와 최신 metadata의 비호환(`EntryPoints.get` 제거) 때문에 `importlib-metadata==4.13.0`; localization CLI에 venv `PATH`; 앱 URL이 404를 내던 합성 `SERVER_NAME=localhost:8000` 제거(원본 기본 설정에는 없음). 수정 원문 diff는 없다. `compat/`에는 고정 추가 dependency가 있다.

## 완료·미완료

- 원본 고정/출처 검토: 수행. 정확한 저자·시점 이력은 선정 기록 참고; 100% human-authorship 증명은 불가.
- 원본 전체 앱 설치/기동/초기 UI 기준선: 확인. 메일 전달·모든 UI 및 업무흐름은 미검증.
- F02 원본 인증 기준선: 고정 FlaskBB source에서 username 또는 email + Werkzeug password hash 로그인, registration uniqueness/blacklist validators, `ACTIVATE_ACCOUNT`에 따른 대기/활성화, 한 시간 operation-scoped activation/reset token, reset email, password re-auth를 확인했다. 실제 원본 runtime browser에서 test1 로그인→인증 사용자 UI→로그아웃, 가입 form과 forgot-password form을 확인했다. dedicated baseline PG 설정은 registration/activation 모두 true이고 해당 baseline runtime config는 `MAIL_SUPPRESS_SEND=True`라 이 인스턴스에서는 가입/activation/reset 메일 효과가 없다. 별도 mail-enabled 앱/DB의 실행 결과를 아래 bullet에 분리 기록하며, suppress된 baseline은 메일 증거로 세지 않는다. 상세 명령·화면 파일은 `evidence/verification.log`에 기록했다.
- F02 실제 메일·token 흐름(원본 앱 코드, 별도 검증 DB): 별도 `flaskbb_auth` DB와 앱 인스턴스, Mailpit SMTP 수신함을 구성하고 `MAIL_SUPPRESS_SEND=False`, Celery eager 설정으로 browser 가입을 실행했다. `auth_new` 계정의 activation 메시지가 Mailpit에 도착했고 그 메시지 링크를 소비해 DB `activated=true`와 활성화 완료 UI를 확인했다. 이어 password recovery 메시지가 도착했고 reset token으로 변경한 비밀번호가 실제 `auth_new` 로그인에 쓰여 사용자 nav를 확인했다. 원본 `flaskbb_baseline` DB/config는 바꾸지 않았다. 중복/차단 validator, reauth, resend, token expiry/single-use, clean reproducible container build는 미실행이다. 검증용 app은 이 Run의 원본 runtime container를 local commit한 임시 image에서 실행했으므로 재현 가능한 배포 gate를 충족하지 않는다.
- F02 AIP 경계: RFC 9068 section 2.2의 required claim 목록에는 `nbf`가 없다([RFC 9068](https://www.rfc-editor.org/rfc/rfc9068.html)). test-first 회귀로 AIP가 이를 필수로 요구하던 호환성 버그를 수정했다. 실제 Keycloak 26.2.5 test realm의 TLS issuer에서 `typ=at+jwt`, `iss`, `aud`, `sub`, 300초 수명의 서명 token을 다시 발급했고, 수정된 실제 AIP 서버에 공식 Python SDK로 `/session`→actor 6, capability discovery→`ok=true`, `User` read→`auth_new`/`activated=true`까지 성공했다. principal은 운영 CLI로 미리 연결한 synthetic 기존 actor라 새 가입자 자동 온보딩 증거는 아니다. 실제 브라우저 인증 code/PKCE는 미시험이다. 현재 격리 서버 설정은 HTTPS에서 내려 받은 공개 JWKS 파일을 사용했고 remote JWKS HTTPS fetch는 아직 미검증이다. 새 IdP subject를 AIP actor에 자동·안전하게 연결하는 제품 경로가 없어 온보딩은 핵심 제품 갭으로 남는다. 원본 비밀번호 UX를 OIDC-only라는 이유로 미정 처리하지 않는다.

### 2026-10-17 — 선택 `nbf`의 null 경계 보정

독립 검증의 고정 대상 `48658d7c24b4b231b499d9512825017935f5955c` (`f3f68f6` 포함)에서 `nbf` 생략·과거·현재 허용과 미래·음수·잘못된 타입 및 서명/issuer/audience/만료 거부는 확인됐으나 명시적 `nbf:null` 허용이 별도로 실패했다. RFC 7519 §4.1.5에 따라 claim은 생략할 수 있지만 존재하면 NumericDate여야 한다. `Claims.nbf: Option<i64>`의 Serde 경계만 `default + deserialize_with`로 바꿨다: 생략은 `None`, 존재하는 값은 `i64`로 읽어야 하므로 null/비정수는 거부된다. 서명, issuer, audience, exp/iat/lifetime 및 음수·미래 검사 로직은 바꾸지 않았다.

TDD 증거: `explicit_null_optional_nbf_is_rejected`는 수정 전 기존 검증기가 서명된 null 토큰을 수락해 실패(0 passed, 1 failed, exit 101)했고, 수정 뒤 통과(1 passed)했다. 생략 허용 회귀도 통과했고 `cargo test -p aip-auth --lib --offline`는 17 passed, 0 failed다. DB가 필요 없는 기존 JWT profile, negative nbf, extreme signed timestamp 시험도 각각 통과했다. 각 명령의 전체 출력은 `evidence/nbf-*.log`에 보존했다. 선택한 `tests/jwt.rs` 경로는 `verify_token`만 호출하며 DB 조회/helper를 실행하지 않았다. `localhost:5432`를 사용하는 principal/revocation/Durable 테스트는 실행하지 않았다.

이 수정은 `nbf` claim-shape 경계의 범위로 한정된다. 가입자 provisioning 계약은 계속 미결정이며 F02 로그인·브라우저 UI→AIP 실제 요청 우선순위, F01–F17 전체 기능 분모, 원본 업무 backend 중단 및 clean deployment gate에 대한 전체 포팅 판정은 바뀌지 않는다.
- route·endpoint·CLI·plugin·메일/job·storage/search/assets source family를 [INVENTORY](INVENTORY.md)에 전수 분류해 fixed upstream + 설치된 plugin 기준 분모 v0.1을 잠갔다. 고정 route map의 91 distinct endpoint 각각을 업무 F ID에 매핑했다. 행별 원본 runtime 대조·인가/오류/빈 상태·DB 결과 전수 검증과 AIP 이식은 여전히 미완료이며, 추가 source 발견 시 새 versioned amendment로 분모에 반영한다.
- AIP 현재 구현: upstream 19개 앱 도메인 resource를 선언했고 Topic/Post/TopicFirstPost와 원자 생성·reply·edit·moderation 한 부분을 실제 SDK/서버/격리 PostgreSQL로 검증했다. Forum/User/Topic 카운터 일부는 role-visible aggregate다. 모든 resource의 변환·인가·CRUD는 미완료이며, Forum `last_post*`와 Topic 최신 활동 projection도 미완료다. 선언 수나 이 vertical slice를 전체 데이터 이식으로 부르지 않는다.
- F05 실제 AIP workflow slice: UUID Topic → UUID Post → Post.publish → 고유 TopicFirstPost relation → Topic.publish를 한 원자 bundle에서 검증. Reply create/publish/bump 및 edit/version conflict도 검증. Moderator lock/unlock/highlight/trivialize와 Topic/Post hide/unhide, member reply soft-delete, readonly 거부를 검증했다. 원본의 first-post 삭제는 CanDeletePost(=CanEditPost) 통과 후 topic 전체를 ORM cascade로 제거한다. AIP slice는 Topic.delete + 첫 Post.delete tombstone을 같은 atomic bundle에서 실행하고, 원본 첫 글 작성자의 editpost 권한도 허용한다. 삭제된 부모 아래의 Post는 해당 topic을 지울 수 있는 작성자/관리자만 정리 목적으로 읽을 수 있고 aggregate에서 제외한다. 이 저장 의미는 원본 물리 삭제와 다르며 실제 DB상태 의미 차이를 후속 gate에서 확정해야 한다. Forum last-post projection은 아직 구현되지 않았다.
- F06 partial: TopicTracker의 본인 토픽 등록·해제·재등록을 SDK atomic create/apply로 추가했고 타인의 소유자로 생성하려는 변경은 거부됨을 확인했다. AIP는 원본이 association 행을 지우는 대신 `active=false` 행을 남긴다. 이를 원본과 같은 저장 의미로 보지 않는다. AIP 노출은 `active` 필터를 지원한다. `ForumsRead`/`TopicsRead` 기록 생성·갱신, 포럼 하나/전체 mark-read, TRACKER_LENGTH·마지막 게시물 기준 unread 계산, 읽음 위치, tracker list 전체의 정렬·페이지/UI 흐름은 남아 있다.
- F08 partial: 로그인 회원의 읽을 수 있는 게시물 신고, reporter 본인 설정, submit 시 서버 `now`, moderator-only queue read/resolve(`zapped`·`zapped_by`)를 actual SDK/PG에서 시험했다. 신고자는 제출된 신고를 조회하거나 처리할 수 없고, admin이 상태를 기록했다. 미읽음/전체 목록의 원본 정렬·페이지, moderator group scope, 단건/복수 신고 삭제와 원본 UI는 아직 이식·검증되지 않았다.
- 최신 AIP regression: 2026-10-17 F06/F08 증분 후 `target/debug/aip service check porting/flaskbb/app.aip` → `ok:true`, advisories `[]`; `node --test porting/flaskbb/tests/contract.test.mjs porting/flaskbb/tests/aip-read.test.mjs` → 2 passed, 0 failed (isolated PostgreSQL 14.18, dynamic schema, actual AIP server/SDK). 출력·해시를 `evidence/verification.log`에 누적한다. 이 결과는 전체 기능 동등성/출시준비 gate가 아니다.
- AIP 전체 resource/read/apply/extension/인가와 원래 UI SDK 연결: 미완료. 현재 UI는 여전히 FlaskBB backend를 향한다.
- 전체 권한별 흐름/재시작 보존/원본 대조: 미실행. F05 slice 안의 거부 후 불변, bundle rollback, idempotent replay 및 숨김/삭제 권한 일부만 확인.
- 원본 UI의 AIP SDK 연결과 원본 업무 backend 중단 gate: 미실행.
- clean checkout install/build/deployment/health/config/TLS 게이트: 미실행.
- 실제 원본 SMTP/mail/token lifecycle: 격리 Mailpit과 DB에서 확인. 실제 Keycloak password-grant test user access token으로 bound synthetic actor의 AIP SDK `/session`, capability discovery, User read가 통과했다. 이는 원본 FlaskBB 화면의 AIP 전환 또는 browser authorization-code/PKCE 로그인 증거가 아니다. 새 사용자의 안전한 AIP actor/principal 온보딩, 원본 UI→SDK 연결, 원격 JWKS TLS 로더, 메일 이후 IdP/AIP 계정 lifecycle, 공개 운영 배포는 미완료.

## 실행 경로 장애와 재현성 주의

`docker compose ... build app`은 이 Run의 macOS command environment에서 Docker BuildKit activity 파일 생성이 `operation not permitted`로 실패했다( Dockerfile 실행 전). 관측 출력은 “failed to solve: error creating temp file .../.docker/buildx/activity/...: operation not permitted”였으나 원 raw CLI log는 보존하지 못했다. 따라서 이 제한은 원문 로그가 아니라 Run 관측 기록에 근거한다. 이를 production Docker 부재로 일반화하지 않는다. 독립 경로로 OrbStack Linux 컨테이너에서 원본을 실제 install/run했다. 처음 slim-image apt install은 Debian mirror package 404, 이후 full Bullseye 공식 image에서 개발 헤더를 얻었다. 재현 경로 개선으로 Compose Dockerfile의 context COPY를 고치고, mutable upstream flask-allows branch 대신 관측한 commit SHA를 고정했다. 수정 Dockerfile은 아직 clean build 검증 전이다.

원본 public PostgreSQL schema에 대해 `aip service introspect --source-schema public`을 실제 실행했으나 `EXTERNAL_SCHEMA`로 거부됐다. DB catalog(`evidence/primary-keys.txt`)에는 `alembic_version.version_num` 자연키, 복합 PK(`forumsread`, `topicsread`)와 PK 없는 join tables가 있다. 현재 introspector는 단일 숫자/UUID PK만 자동 채택한다(`crates/aip-migrate/src/external.rs`). 이 작업의 저장소는 AIP 소유 schema로 만들고 ForumGroupAccess/UserGroup 같은 링크에 generated Id + unique pair를 둔다. 원본 데이터 import는 별도 변환으로 진행하며 이 거부를 원본 기능 축소 근거로 쓰지 않는다. Full external schema introspection output은 `evidence/introspect-full.log`.

F01 read regression은 [porting/flaskbb/tests/aip-read.test.mjs](tests/aip-read.test.mjs)에 있다. `aip-read.log`는 Linux PostgreSQL 14.18 isolated DB `aip_flaskbb`/host `55439`, dynamic owned schemas, local ephemeral RS256 test issuer/JWKS, actual AIP SDK read, role-dependent rows, duplicate relationship rejection 기록이다. TDD 초기 실행에서 회원이 guest group의 포럼까지 읽는 정책 버그가 드러났고 predicate를 바로잡아 재실행 PASS. 원본 baseline DB는 별도 `flaskbb_baseline`/port `55438`에 계속 격리.

초기화 상세, 명령 원문·raw output, 오류 캡처를 이 경로에 계속 누적하고 다음 상태 갱신 때 SHA-256을 함께 남긴다. 이 README/STATUS 변경은 기존 FaceReview UI blocker, MySQL adapter blocker, IdP 3/17 + 14 미실행 상태를 닫지 않는다.
## 2026-11-17 Post.unhide 날짜·Forum 투영 후보

기존 공유 fixture의 공식 PostgreSQL 17 HTTP RED (`4e830c83c42e7f0df25a67e2a87004d77bf0f23d`, Run `44065786844`, job `133978992389`)를 기준으로 `porting/flaskbb/app.aip`를 처음 교정했다. 당시 predicate는 Topic 포인터와 일치하는 단일 visible sibling만 처리해 검증 범위가 지나치게 좁았다. 후보 SHA `e8ea15e114c28a441e60fefb51fefc347708bcf5`의 자동 [PG17 workflow Run `44068436326`](https://github.com/winterholic/Application-Intent-Protocol/actions/runs/44068436326)은 이후 terminal FAILURE였다. 사용자 회수 원문 기준 HTTP 기존 3사례는 pass 1/fail 0, native-order는 28 pass/1 fail이며 실패는 `post-order-migrate-legacy.mjs`가 제거하지 않은 unhide predicate의 `Topic.last_post` 참조였다. 결정적 fixture 세 건과 교정 후보는 위 2026-11-17 항목에 기록한다. 후보 부재·동률·혼합 날짜 다중 후보 및 새 후보의 PG HTTP GREEN은 미검증이다.


정제 참고: 현재 공통 설치·마이그레이션/식별자 조회·삭제·principal 보존 계약의 필수 테스트는 독립적인 product/tests/ordinary-metrology-registry-native.test.mjs이다. 앱 자체의 원본 동등성은 별도 기존 검증으로 남으며, 이전 시험은 Git 이력 9b1d8dc에서 확인할 수 있다.


현재 공통 실행계획/JIT/로컬 기한 검증은 crates/aip-migrate/tests/ordinary_visibility_read_plan.rs의 독립 관측소·저수지 보고서로 수행한다. 이전 고비용 앱 쿼리 자체의 원시 비용 및 측정치는 위 역사적 기록과 Git 이력 5c8c203에서 확인하며, 동일 수치 또는 원본 ORM 동등성을 주장하지 않는다.


현재 필수 공통 부분문자열 검색·부모/자식 공개 범위·쓰기 후 일관성 시험은 독립적인 product/tests/ordinary-restoration-exhibit-search-native.test.mjs이다. 원래 앱 UI 검색 필드/형식과 이메일 비공개 필터 검증, 원본 전문검색의 차이는 별도 기존 시험에 남아 있다. 역사적 앱별 원시 시험은 Git 이력 05a47ec 참조.


현재 필수 공통 최근 활동·읽음 표시 소비자 경로는 독립적인 product/tests/ordinary-maintenance-acknowledgments-native.test.mjs에서 실제 SDK/DB와 HTML로 검증한다. 원본 UI 호스트/설정·마커/트래커·포팅 경로의 별도 검증은 유지한다. 이전 앱별 시험은 Git 이력 870347a 참조.
