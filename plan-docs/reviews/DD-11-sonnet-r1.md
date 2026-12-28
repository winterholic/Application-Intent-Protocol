# DD-11 독립 비판 (Sonnet, 1라운드)

> Repository purification note: historical application-specific references were retired. Retained assertions describe historical design or evidence at the old revision, not current independent acceptance.

> 검토 대상: `plan-docs/decisions/DD-11-client-cache-invalidation.md` (초안, 미결정)
> 기준: `docs/PRINCIPLES.md`(§2, §4 관문), 창시자 인계 의제 14(`founder-intent-handoff-2026-10-03.md` 691~710행), PART I §1(34~79행), 운영 규칙(`design-operating-rules-2026-10-03.md`)
> 근거 코드: historical application evidence (retired; not current proof) 프론트 `app/` 전체, historical application evidence (retired; not current proof) 백엔드 `domain/` 서비스, AIP PoC `crates/aip-pg/src/writes.rs`, `crates/aip-runtime/src/subscribe.rs`
> 표기: 사실 주장 뒤 괄호에 파일:행. 직접 확인하지 못한 것은 "확인 못함".

---

## 1. 사실 검증

| # | DD-11의 주장 | 판정 | 근거 |
|---|---|---|---|
| 1-1 | `invalidateQueries` 34곳 | **맞음** | `grep -rn invalidateQueries app/` 결과 34행 |
| 1-2 | React Query 5.x, `package.json` 12행 | 맞음 | `"@tanstack/react-query": "^5.66.11"` (`package.json:12`) |
| 1-3 | `useClubFinanceMutation.tsx` 13~22행 예시 | 맞음 | `useClubFinanceMutation.tsx:13~22`. 문서 코드는 줄바꿈만 다듬은 요약 |
| 1-4 | "34곳이 사라진다"(이탈 방지 점검 124행) | **과소 서술** | 아래 1-5 |
| 1-5 | 조회 키는 `queryKeys.ts`와 각 훅에서 정한다 | 부분적으로 맞음 | `constants/queryKeys.ts`에는 8개뿐. 나머지는 리터럴(`["club", clubId, "finance-records"]` 등)이 훅 파일에 흩어져 있음 |
| 1-6 | "historical application evidence (retired; not current proof)의 쓰기 뒤 무효화가 34곳에 손으로 적혀 있다" | **범위가 좁게 잡힘** | 아래 1-7 |
| 1-7 | (문서에 없음, 누락) 캐시를 안 거치는 쓰기·읽기 | 중요 누락 | 아래 |
| 1-8 | PoC 쓰기 분석 `writes.rs`가 변경 집합 수집의 선례(C.2 71행, E3) | **틀림** | 1-9 |
| 1-9 | PoC 구독은 매 재조회마다 권한 재평가(C.2 70행) | 맞음 | `subscribe.rs:8~11`, `refresh` 430~462행 |

**1-5/1-6/1-7 상세 (34가 전체가 아니다).**
- `useMutation(`은 31곳(`grep -rn "useMutation(" app/`). 이 중 26곳이 `invalidateQueries`를 부른다(34호출 = 26개 훅 33호출 + 컴포넌트 1호출 `(club)/club/activityHistory/components/activityCreateForm.tsx:164`, `finally` 블록 안).
- 캐시 조작이 **전혀 없는** 쓰기 훅 5개: 북마크 추가·삭제(`hooks/club/useToggleClubBookmark.tsx:10,14`), 임시 지원 수정(`hooks/apply/useApplyMutation.tsx:83~`), 모집 삭제·마감은 `invalidateQueries`가 아니라 **`setQueryData`로 캐시를 직접 고친다**(`hooks/club/recruitment/useClubRecruitmentMutation.tsx:51,76`). DD-11은 이 두 방식(상태를 손으로 고침, 로컬 state로 대체)을 언급하지 않는다.
- `useMutation` 밖에서 컴포넌트가 API 쓰기를 직접 부르는 곳이 많다. 회원 역할 변경·위임·삭제(`(club)/club/management/members/content/ClubMemberContent.tsx:101,116,155`), 활동 삭제·좋아요(`components/dropdown/postBox.tsx:81,122`), 동아리 정보 수정(`components/bottomSheet/modifyClubInfoBottomSheet.tsx`의 `updateClubWithFiles`). 이들은 React Query 캐시를 쓰지 않고 `.then`으로 목록을 다시 불러온다(`ClubMemberContent.tsx:187`, `components/card/clubWithdrawalCard.tsx:113`). 쓰기 응답이 곧 새 목록이기도 하다(`api/member/api.ts:132~150`이 `ClubMemberListRes`를 돌려줌).
- `useQuery`가 있는 파일은 9개뿐이고(`grep -rln "useQuery\b"`), 그 안의 고유 키는 약 20개다.

**함의.** (1) "프론트 무효화 34곳이 사라진다"는 약속은 **이미 React Query를 쓰는 부분**에 대해서만 성립한다. 나머지 읽기·쓰기는 로컬 state와 직접 재호출이라 M2의 SDK가 가져가려면 historical application evidence (retired; not current proof)가 SDK 캐시로 읽기 전체를 옮겨야 한다. 이것은 이탈 방지 점검의 "JS/Python 생태계" 항목에 걸린 비용이다. (2) 반대로 낡음 문제의 실제 규모는 34곳보다 크다(2장의 "빠짐").

**1-8 `writes.rs`는 변경 집합 수집기가 아니다.** `crates/aip-pg/src/writes.rs`는 "프로그램 전체에서 어떤 엔티티 필드가 절대값으로 대입되는지"를 정적 분석해 버전 트리거의 동시성 판단에 쓴다(`writes.rs:1~5` 모듈 주석, `absolute_fields`/`delta_fields` 11~18행). 실행 시 어떤 행이 바뀌었는지가 아니라 **선언된 command 본문의 대입 구문**만 훑는다. DD-11이 "선례"라고 쓴 C.2 71행과 E3는 근거가 약하다. 실제로 PoC에서 "무엇이 바뀌었나"에 가장 가까운 장치는 `crates/aip-pg/src/plan/subscribe.rs:73~91`의 **테이블 단위 문장 트리거**(`AFTER INSERT OR UPDATE OR DELETE OR TRUNCATE ... FOR EACH STATEMENT` → `pg_notify('aip_changed', TG_TABLE_NAME)`)다. 페이로드는 테이블 이름뿐이고 행 id·필드는 없다. 구독이 읽는 테이블 집합은 컴파일된 질의에서 뽑는다(`aip-pg/src/plan/subscribe.rs:20` `tables_in(&query)`). 즉 PoC의 선례는 "읽기가 어느 테이블을 보는가"(읽기 쪽 의존)이며 "쓰기가 어느 행·필드를 바꿨나"가 아니다.

**1-9 보완.** 구독의 재실행은 구독자 권한으로 질의를 다시 돌려 이전 결과와 값 비교 후 다를 때만 보낸다(`subscribe.rs:430~455`). 이것은 "변경 집합"이 아니라 **재조회 후 비교(diff)**이며 변경 집합 노출 문제(I5)가 구조적으로 생기지 않는다. 4장에서 대안으로 다시 쓴다.

**기타 사실.**
- 문서 22행 "34곳, 10-03 grep 기준"은 재현됨. 다만 `setQueryData` 2곳과 컴포넌트 직접 호출을 세지 않았다.
- B.2의 "클라이언트 캐시와 무효화 정보 전달은 없다(인계 기록, T13)"는 `T13-frontend-sync.md` 표의 "없음"과 일치한다. 코드로 별도 확인하지 않았다(확인 못함: PoC 전체에서 SDK 디렉터리 유무는 이번 범위 밖).

---

## 2. E1: 무효화 호출 대조 표

방법: 34개 호출을 쓰기 단위 22묶음으로 묶고(같은 훅의 연속 호출은 한 줄), 백엔드 서비스를 읽어 그 쓰기가 실제로 바꾸는 행·파생 값·부수 효과를 대조했다. 백엔드 경로 접두는 [historical source retired]. 프론트 접두는 [historical source retired].

캐시 정책 참고: 전역 `staleTime`은 60초, `refetchOnWindowFocus: false`(`providers/QueryClientProvider.tsx:19,21`). 알림·동아리 정보·공지는 `staleTime: 0`(`useNotificationQuery.tsx:29,65`, `useClubInfoQuery.tsx:14`, `useClubNoticeQuery.tsx:15`), 지원서 총수는 `Infinity`(`useApplicationQuery.tsx:48`). 따라서 "빠짐"의 실제 증상은 `staleTime 0` 읽기는 다음 마운트에서 회복되고, 전역 기본(60초) 읽기는 최대 60초 낡은 채 남는다.

| # | 호출 위치(프론트) | 쓰기 | 백엔드가 실제로 바꾸는 것 | 판정 |
|---|---|---|---|---|
| 1 | `useClubFinanceMutation.tsx:16,19` | 회계 기록 추가 | `FinancialRecord` 행 하나 추가만(`club/financial/FinancialRecordService.java:46`). **잔액은 저장 컬럼이 아니라 합계 질의**(`:42` `findTotalByClub`). 목록 응답에는 페이지 마지막 기록 이전 누계가 들어간다(`:73` `totalBeforeLast`) | 정확. 단 DD-11 B.3의 `Club.balance` 필드 변경은 현실과 다름(3-4절) |
| 2 | `useClubHelpMutation.tsx:16` | FAQ 추가 | FAQ 행 추가(`club/faq/ClubFaqService.java:39`) | 정확 |
| 3 | `useClubHelpMutation.tsx:41` | 질문 추가 | 질문 행 + 동아리 알림 생성(`club/question/ClubQuestionService.java:51` `sendClubQA`) | 질문 목록은 정확. 동아리 알림 목록(`["club",clubId,"notifications"]`)은 운영진 캐시 문제라 **타 사용자**(M3 영역) |
| 4 | `useClubHelpMutation.tsx:58` | 답변 추가 | 답변 행 + 질문자에게 알림(`club/question/answer/ClubAnswerService.java:47`) | 행위자 기준 정확. 질문자 알림은 타 사용자 |
| 5 | `useClubApplyFormMutation.tsx:27` | 지원서 양식 등록 | 확인 못함: `ApplyFormService` 쓰기 본문을 읽지 않음. 모집 등록이 "동아리의 가장 최근 양식"을 읽는 것(`RecruitmentService.java:96` 이하 `findFirstByClubOrderByCreatedDateTimeDesc`)으로 보아 양식이 갱신이 아닌 새 행일 가능성이 있음 | 판정 보류 |
| 6 | `useClubNoticeMutation.tsx:14(helper),24` | 공지 추가 | 공지 + 이미지 행, **동아리 전원에게 멤버 알림**(행위자 포함)(`club/notice/ClubNoticeService.java:70~72`) | 공지 목록·`myClubList`(최신 공지 시각, `club/club/ClubListService.java:86`)는 정확. **행위자 본인의 `["my","notifications"]` 빠짐**(`staleTime 0`이라 증상 작음) |
| 7 | `useClubNoticeMutation.tsx:14,37` | 공지 수정 | 공지 필드·이미지 | 공지 목록 + 상세 정확. `myClubList`는 생성 시각만 쓰므로 수정에 영향 없음, 무효화 안 한 것이 옳음 |
| 8 | `useClubNoticeMutation.tsx:14` | 공지 삭제 | 행 삭제 → **"가장 최근 공지"가 바뀐다** | **빠짐**: `myClubList`(`ClubListService.java:86`이 최신 공지 시각을 읽음, 추가에서는 무효화하면서 삭제에서는 안 함. 기본 60초 stale) |
| 9 | (직접 호출) `components/dropdown/postBox.tsx:122` | 활동 삭제 | 활동 + 이미지 행 삭제(`club/activity/ClubActivityService.java:144`) → 최신 활동 시각이 바뀜 | **빠짐**: `myClubList`(`ClubListService.java:87`). 이 호출은 훅이 아니라 컴포넌트 직접 호출이라 무효화 코드가 없음 |
| 10 | `activityCreateForm.tsx:164` | 활동 생성·수정 | 생성은 행 추가, 수정은 본문·이미지 변경(`ClubActivityService.java:89,112`)이며 생성 시각은 그대로 | `myClubList`는 생성에만 필요. **과잉**: `finally` 안이라 **실패 시와 수정 시에도** 무효화. 활동 목록·상세는 RQ 밖 |
| 11 | `useMyClubMutation.tsx:39` | 링크로 가입 | `ClubMember` 행 추가(`club/club/invite/InviteService.java:64`) | 정확(`myClubList`). 동아리 정보의 viewer 필드(`clubMemberData`)는 `staleTime 0`로 회복 |
| 12 | `useMyClubMutation.tsx:62` | 알림 초대로 가입 | `ClubMember` 추가 + **내 알림 삭제**(`InviteService.java:112` `deleteAlarmsByClubId`) | `myClubList` 정확. **`["my","notifications"]` 빠짐**(쓰기가 알림을 *지운다*) |
| 13 | `useMyClubMutation.tsx:80` | 동아리 탈퇴 | `quitClubMember`: 회원 행 삭제 전에 **댓글·활동·공지·출석의 작성자·회원 참조를 일괄 UPDATE**(`club/clubmember/ClubMemberService.java:164,170~175` `deleteClubMember` 보조 메서드, `ON DELETE SET NULL` 대용) + 동아리 알림(`:166`) | `myClubList` 정확. 빠진 것: 이 동아리 범위 캐시 전부(공지 작성자, 일정의 출석자 상위 3명이 바뀜). 행위자는 접근을 잃으므로 **갱신이 아니라 폐기**가 맞음. 갱신하면 403 재조회 |
| 14 | `useMyClubMutation.tsx:100` | 동아리 폐쇄 | 동아리 삭제 + 북마크한 회원들에게 알림(`club/club/ClubService.java:129~148`) | `myClubList` 정확. 동아리 범위 캐시 폐기 없음(이동하면 영향 작음) |
| 15 | `useClubRecruitmentMutation.tsx:25,28` | 모집 등록 | 모집 행 + 북마크 회원 알림(`recruitment/recruitment/RecruitmentService.java:96~131`) | 목록·진행 중 모집 정확 |
| 16 | `useClubRecruitmentMutation.tsx:51` | 모집 삭제 | 행 삭제(`RecruitmentService.java:163`) | 목록은 `setQueryData`로 직접 제거. **빠짐**: `["clubActiveRecruitment",clubId]`, `recruitmentDetail(id)` |
| 17 | `useClubRecruitmentMutation.tsx:76` | 모집 마감 | `isEarlyClosed` 설정 + 북마크자·임시지원자 알림(`RecruitmentService.java:133~160`) | 목록에 `"CLOSED"` 문자열을 **프론트가 직접 씀**. **빠짐**: 진행 중 모집, 모집 상세. 서버 파생 상태를 클라이언트가 재구현 |
| 18 | `useClubEventMutation.tsx:29,52,74,98,122,145` | 일정 추가·수정·삭제, 출석 등록·삭제·키 출석 | 일정 행, 출석 행. 일정 목록 응답은 일정마다 **출석자 상위 3명과 출석 총수를 조합**(`club/event/ClubEventService.java:82~` `findClubEvents`) | 6곳 모두 `clubEventList` 정확. 일정 추가는 동아리 전원 알림(`:57`)이라 **알림 캐시 빠짐**(`staleTime 0`). **과잉(거침)**: 일정 하나 변경에 전체 페이지 무효화 |
| 19 | `useApplyMutation.tsx:38,39` | 지원 제출 | `Apply` 행 + 동아리 알림(`recruitment/apply/ApplyService.java:65~91`) | 내 지원 목록 + 모집 상세 정확(상세에 `isMyApply` 류 viewer 값이 있음, DD-01 206행) |
| 20 | `useApplyMutation.tsx:67,68` | 임시 지원 저장 | `ApplyTemp` 행 | 정확 |
| 21 | `useApplyMutation.tsx:83` (무효화 없음) | 임시 지원 수정 | 필드·파일 교체(`recruitment/apply/temp/ApplyTempService.java:81`) | 확인 못함: 임시 지원 목록 DTO에 수정되는 필드가 있는지 읽지 않음. 있으면 **빠짐** |
| 22 | `useApplyMutation.tsx:111,114` / `137,138` | 임시 지원·지원 삭제 | 행 삭제(`ApplyTempService.java:108`, `ApplyService.java:177`) | 정확 |
| 23 | `useApplicationMutation.tsx:33,39` | 지원 상태 변경(승인·거절·면접) | 승인은 `Apply` 상태 변경 + **`ClubMember` 행 생성**(`ApplyService.java:121`) + 지원자 알림, 거절·면접은 상태와 알림 | 지원 목록·상세 정확(`["club","applications",clubId]` 접두라 `fixed-total-size`까지 덮음). 승인의 **회원 목록 증가는 빠짐**(RQ 밖 컴포넌트가 직접 재조회) |
| 24 | `useNotificationMutation.tsx:18,35` | 알림 읽음 | 읽음 플래그, 목록 응답에 읽지 않은 수 포함(`club/alarm/ClubAlarmService.java:45`) | 정확 |
| 25 | (직접 호출) `ClubMemberContent.tsx:101,116,155` | 역할 변경, 위임, 삭제 | 역할·삭제, 삭제는 13번과 같은 `deleteClubMember` 연쇄 UPDATE(`ClubMemberService.java:133`) + 알림 | 무효화 코드 없음. 쓰기 응답이 목록이라 목록은 회복. **연쇄로 바뀐 공지·일정 캐시는 빠짐** |
| 26 | (직접 호출) 북마크 `useToggleClubBookmark.tsx:10,14` | 북마크 추가·삭제 | 간선 행 | 캐시 조작 없음. `clubInfoSection.tsx`가 `isMyBookmark`를 **로컬 state**에 복사(`:46,50,74`)해 서버 값과 이중 상태. 북마크 목록 캐시(있다면)는 확인 못함 |

### 집계

- 백엔드 코드로 **빠짐이 확인된 것**: 8, 9, 12, 13, 16, 17, 25 (그리고 6·18의 알림). 알림은 `staleTime 0`이라 증상이 작고, `myClubList`(8, 9)와 모집 계열(16, 17)은 실제 낡은 화면을 만들 수 있다.
- **과잉**: 10(실패 시·수정 시 무효화). 거친 단위(18의 전체 일정 페이지)는 과잉이 아니라 정밀도 한계.
- **프론트가 서버 파생을 재구현**: 17(`"CLOSED"` 직접 대입), 26(북마크 로컬 state).
- 정확: 1, 2, 7, 11, 15, 19, 20, 22, 24 및 6의 목록·`myClubList`.
- 한 줄 평가: 확인한 26개 쓰기 경로 중 7개가 빠짐을 가졌다. 문서 E1이 상정한 "M1은 빠뜨린다"는 가설은 **이 코드에서도 확인된다**. 다만 이것은 **"쓰기가 무엇을 바꾸나"를 안다고 해서 해결되는 종류가 아니다**(아래 3장, 8·9·13·25번은 *파생 값*과 *연쇄*가 원인).

### 이 표가 M2에게 던지는 시험

M2가 맞히려면 엔진이 다음을 알아야 한다.
1. 8·9: 쓰기가 삭제한 행이 어느 *파생 읽기*(`MAX(createdDateTime)`)의 입력인가. 이 의존은 쓰기 쪽에 적혀 있지 않고 **읽기 쪽 식**에 있다.
2. 13·25: 선언된 작업의 연쇄 UPDATE(작성자 NULL 처리). historical application evidence (retired; not current proof)는 서비스 메서드 안의 JPQL 4개다. AIP에서는 FK 동작으로 선언되거나 확장 동작 안의 SQL이 된다.
3. 12: 쓰기가 *다른 리소스의 행을 지움*(알림). 변경 집합에 `delete` 연산이 필요하다.
4. 6·18·19: 알림 생성은 `@TransactionalEventListener` + `REQUIRES_NEW`로 **본 쓰기와 별개 트랜잭션**에서 일어난다(`club/alarm/ClubAlarmService.java:50~51`, `member/alarm/MemberAlarmService.java:36~37`). 요청 트랜잭션에서 수집한 변경 집합은 이 행을 보지 못할 수 있다(확인 못함: 이벤트 리스너 실행이 응답 직렬화 전에 끝나는지는 Spring 설정 의존이며 이번에 확인하지 않음).

---

## 3. 철학 정합성과 DD-01~10 불일치

### 3-1. DD-10 VV-5와의 정면 충돌(가장 큰 불일치)

- DD-10 VV-5: "viewer 값이 든 응답은 HTTP·CDN 공유 캐시에 넣지 않는다(`private`). **viewer 값 결과 캐시는 T13 설계 전에는 쓰지 않는다**"(`DD-10-viewer-derived-values.md:98`). T13의 최신 결정 문서가 DD-11이라고 `T13-frontend-sync.md:4`가 말한다.
- 그런데 DD-11 본문에는 viewer 값, `VV-5`, 행위자별 캐시 분리에 대한 언급이 **한 줄도 없다**(DD-11 전체 133행에서 DD-10은 참조 목록에도 빠짐. 6행 "관련"에 DD-01·02·07·08만 있음). 결과적으로 DD-10이 걸어 둔 조건("T13이 설계되면 viewer 값 캐시 허용")이 **어느 문서에서도 닫히지 않는다**.
- historical application evidence (retired; not current proof)의 실제 비중: DD-10 B.1은 보는 사람 기준 값이 11개라고 했고 K1~K5가 9개다(`DD-10:20~35`). 모집 상세·목록, 동아리 정보, 댓글 등 **화면 핵심 읽기에 들어 있다**. viewer 값을 뺀 M2는 historical application evidence (retired; not current proof) 읽기 상당수를 설명하지 못한다.

viewer 값이 든 읽기에서 M2가 깨지는 구체 경로:

1. **의존이 읽기 정의 안에 숨는다.** DD-10은 `isBookmarked: "exists bookmarks b where b.member = actor"`처럼 viewer 값을 *서버 리소스 선언*에 두고 호출자는 이름만 고르게 한다(`DD-10:B.3`). 그러면 "모집 목록" 읽기의 canonical 형태에는 `isBookmarked`라는 이름만 있고, 이 값이 `RecruitmentBookmark` 테이블에 의존한다는 사실은 **서버 정의에만 있다**. DD-11 C.2 71행이 "SDK: 읽기의 canonical 형태가 어느 리소스·필드를 보는지 알아야 함"이라 했지만, canonical 형태만으로는 알 수 없다. 북마크 쓰기의 변경 집합(`RecruitmentBookmark`)은 `Recruitment` 읽기와 대조되지 않아 **낡은 `isBookmarked`가 남는다**. 해결은 **읽기 응답에 서버가 계산한 의존 집합(footprint)을 실어 보내는 것**뿐이다. PoC도 이미 그렇게 한다(구독의 `reads`를 컴파일된 질의에서 뽑음, `aip-pg/src/plan/subscribe.rs:20`). 즉 M2는 "쓰기 응답에 변경 집합"만으로 서지 않고 **읽기 응답에도 의존 집합이 필요**하다. DD-11은 한쪽만 설계했다.
2. **의존 집합 자체가 존재를 새게 할 수 있다(I5).** footprint에 행위자가 열람할 수 없는 리소스(예: viewer 식이 참조하는 소유 간선, 행 정책이 참조하는 리소스)가 그대로 나오면 "열리지 않은 관계는 없는 것과 같은 모양"(DD-01 I5, `DD-01:145`)을 어긴다. 열린 리소스 이름만 노출하거나, 불투명 태그로 접어야 한다.
3. **행위자 전환.** 로그아웃, 토큰 만료(VV-6: 무효·만료 인증은 오류, 조용한 비로그인 전환 금지, `DD-10:99`), 대리 접속(DD-02 W-I11 감사 대상)에서 클라이언트 캐시를 비워야 한다. 캐시 키가 행위자를 포함하는지, 전환 시 폐기하는지가 문서에 없다. historical application evidence (retired; not current proof)에서는 `useMyClubListQuery`가 `enabled: isSignIn`으로만 막는다(`hooks/club/my/useMyClubListQuery.tsx:12~15`)이며 로그아웃 시 캐시 폐기는 확인 못함(이번 범위 밖).
4. **남의 쓰기로 낡는 공개 집계.** F1 (가)가 남의 쓰기를 범위 밖으로 두는 것은 의도된 선택이다. 다만 DD-01 I7의 공개 집계(북마크 수 등)는 *남의 쓰기*로 계속 낡는다. 내가 북마크를 누르면 내 `isBookmarked`와 집계는 재조회로 서버 값에 맞춰지지만, 화면을 열어 둔 사이 다른 사람의 변경은 반영되지 않는다. 이것은 오류가 아니라 (가)의 귀결이다. 문서가 "자기 쓰기로 낡는 viewer 값"과 "남의 쓰기로 낡는 공개 집계"를 구분해 (가)가 무엇을 포기하는지 적어야 창시자가 (가)를 고를 때 근거가 된다.

---

### 3-2. 변경 집합은 "엔진이 다 아는가". 경로별 판정

DD-11 C.2는 "불변식·전이·연쇄 삭제로 바뀐 것까지 포함 가능"(69행)이라 했지만 조건을 달지 않았다. 경로별로 보면 다음과 같다.

| 경로 | 엔진이 아는가 | 근거·문제 |
|---|---|---|
| 표준 create/update/delete/transition | 안다 | 엔진이 대상 행을 고른다(DD-02 W-I1·W-I3) |
| bulk, 전체 단위 U4 | 안다. 실패 시 빈 집합 | `DD-07` U4 |
| **bulk, 항목별 U7** | **일부만 성공** | DD-11 C.3-3 "전부 아니면 전무이므로 무효화할 것이 없다"는 U4에서만 참. U7 예외(예: 이미지 업로드, `DD-07:B.2`)에서는 항목별 `ok`에 따라 변경 집합이 나뉜다 |
| 연쇄 삭제·`ON DELETE SET NULL` 대용 | 선언했다면 안다. 아니면 모른다 | historical application evidence (retired; not current proof) 탈퇴·회원 삭제가 작성자 참조를 일괄 UPDATE(2장 13·25번, `ClubMemberService.java:170~175`). AIP에서 FK 동작으로 선언되면 엔진이 알고, 확장 동작 안의 SQL이면 엔진이 SQL을 해석하지 않는 한 모른다 |
| 불변식 repair(W-I5의 "복구 규칙") | 엔진이 실행하면 안다 | `DD-02:W-I5`. repair가 만든 변경도 같은 변경 집합에 합쳐야 한다는 말이 DD-11에 없다 |
| 확장 동작(JS/Python) | **DD-06 선택에 달림** | 확장이 DB 자격 증명을 갖지 않고 엔진 API로만 쓰면 안다. DD-06 F2 (나)(엔진이 앱 프로세스 안, 확장이 DB 직접 접근 가능)는 "개발 규약과 감사로" 막는다고 했다(`DD-06:133`). 그 경우 **변경 집합 보장이 없다**. DD-11이 DD-06 F2 답에 종속됨을 적지 않았다 |
| DB 트리거·직접 SQL 마이그레이션 | 모른다 | DB 수준 캡처만 본다 |
| **반응(reaction)·outbox가 만드는 변경** | **응답 시점에 모른다** | DD-02 W-I7은 알림 같은 외부 효과를 outbox로 두고 DD-06 백그라운드 루프가 처리한다(`DD-06:33`: outbox 디스패치, 스케줄, 잡 워커). historical application evidence (retired; not current proof) 알림도 별도 트랜잭션(`REQUIRES_NEW`)으로 생성된다. 응답에 담긴 변경 집합은 이 행을 포함할 수 없다 |
| **시간 경과** | 쓰기가 없다 | `Recruitment.isRecruiting()`과 `getRecruitmentStatusType()`이 `LocalDateTime.now()`로 SCHEDULED→OPEN→CLOSED를 정한다(`commons/entity/Recruitment.java:108~120`). 아무 쓰기도 없이 모집 상태가 바뀐다. 변경 집합 방식은 원리상 못 잡는다 |
| 불확실한 결과(타임아웃, 5xx 뒤 재시도) | **모른다** | 쓰기가 커밋됐는지 모르는데 응답이 없다. W-I8 재시도 안전(`DD-02`)과 함께 "응답을 못 받은 쓰기의 보수적 무효화"가 필요. DD-11은 "실패 응답은 비어 있다"만 있고 *응답 없음*이 없다 |

**진단.** M2가 "정확하다"는 주장은 *동기 경로*에서만 참이다. 비동기 효과, 시간, 불확실한 결과, 확장 우회 가능 구성은 별도 장치(재검증 주기 `validUntil`, 불확실 결과 시 쓰기 capability의 정적 영향 집합, 수동 `invalidate`)가 필요하다. 이때 `writes.rs`류 정적 분석은 **불확실한 결과에서 "이 capability가 건드릴 수 있는 리소스 집합"을 얻는 데** 쓸 수 있다. 문서는 이 용도를 쓰지 않았고 대신 변경 집합 수집이라는 부정확한 선례로 인용했다.

### 3-3. 변경 집합이 존재를 노출하는 경로(I5, W-I9)

C.3-1은 "볼 수 없는 행·필드는 뭉뚱그리거나 빼라"고만 했다. 목록으로 풀면 다음 경로가 열린다.

1. **연쇄·반응 행의 id.** 회원을 삭제하면 그 회원의 출석·알림이 바뀐다. 삭제자(MANAGER)는 남의 알림 행을 읽을 수 없다. 변경 집합에 `MemberAlarm` 이름과 id가 나오면 "상대에게 알림이 갔다"를 알게 된다. 규칙은 "행위자가 읽을 수 없으면 제외"인데, 제외하면 SDK는 *그 리소스에 의존하는 읽기*를 낡게 두므로 정확성과 I5가 서로를 깎는다(아래 3-4).
2. **필드 이름.** B.3의 `fields: ["balance"]`는 행위자에게 `select` capability가 없는 파생 필드의 존재·변경을 알린다. 필드 열람 정책(DD-01 I1·I2)을 통과한 필드만 나와야 한다.
3. **개수와 길이.** bulk 응답의 `ids` 길이, U7 항목별 `ok` 배열은 정책 필터 이후 대상 수를 드러낼 수 있다. DD-07이 "대상 수 상한, 실행 전 실제 대상 수 검사"를 두므로(`DD-02:W-I4`) 이미 호출자에게 보이는 값인지 확인해야 한다.
4. **쓰기 후 정책(W-I3).** 행위자가 소유권을 넘기는 update는 쓰기 *후* 행위자가 못 보는 행을 낳는다. 변경 집합에 그 id를 싣는지, "무언가 바뀜"으로만 싣는지 정해야 한다.
5. **의존 집합(3-1의 2).** 읽기 응답의 footprint.
6. **구독/푸시 경로(M3).** 변경 집합을 구독자에게 밀면 *구독자가 못 보는 행의 변경*이 타이밍으로 샌다. PoC 구독은 이를 피한다. 테이블 NOTIFY는 이름만 전달하고 구독자 권한으로 *질의를 다시 돌려 값이 다를 때만* 보낸다(`subscribe.rs:8~11, 430~455`). M3를 변경 집합 푸시로 설계하면 PoC보다 후퇴한다.
7. **버전 토큰 대안(4장 A).** 리소스별 단조 증가 카운터는 숨은 행의 쓰기 빈도를 오라클로 만든다. 행위자에게 보이는 결과의 해시(ETag)가 안전하지만 질의를 한 번 돌려야 한다.

### 3-4. DD-11 C.3-4, B.3 예시의 사실 오류

- **C.3-4 "처음에는 리소스·행 단위로 시작해도 정확성은 같다"는 틀렸다.** 행 단위는 *수정·삭제된 행이 이미 캐시에 있을 때*만 맞는다. **생성**은 id가 어떤 캐시에도 없으므로 행 id 대조로는 목록·집계에 닿지 못한다. 필터에 새로 들어오거나 나가는 행, 정렬 때문에 다른 쪽 페이지로 밀리는 행도 마찬가지다. historical application evidence (retired; not current proof)의 회계 목록은 최신순 페이지에 "페이지 마지막 기록 이전 누계"를 싣는다(`FinancialRecordService.java:73`). 새 기록이 한 건 들어오면 *모든 페이지의 누계*가 달라진다. 정확한 하한은 **리소스 단위(+ 파티션 키 예: 동아리)**이고, 행·필드 단위는 *상세(id로 읽기) 읽기에서만 안전한 선택적 최적화*다. 문서 순서(행 단위 먼저, 필드 단위는 선택)를 뒤집어야 한다.
- **B.3 `Club.balance`.** historical application evidence (retired; not current proof) 잔액은 컬럼이 아니라 합계 질의다(`FinancialRecordService.java:42`). AIP에서도 집계(DD-01 aggregate capability)일 것이다. 변경 집합이 `{resource:"Club", fields:["balance"]}`를 내려면 엔진이 "FinancialRecord가 바뀌면 Club.balance가 바뀐다"는 역방향 의존을 *모든 파생 필드에 대해* 유지해야 한다(물질화 뷰 유지와 같은 복잡도). 자연스러운 설계는 변경 집합에는 `FinancialRecord`만 싣고, 읽기의 footprint에 `FinancialRecord`가 있어서 잔액 읽기가 낡는 것이다. 예시가 설계를 잘못 유도한다.
- **8·9번(2장)은 "파생 읽기 의존"의 증거다.** `myClubList`는 `findFirstByClub...CreatedDateTimeDesc`(최신 공지·활동 시각)이라 *삭제*가 낡음을 낳는다(`ClubListService.java:86~87`). 변경 집합에 `ClubNotice delete`가 있어도 SDK가 `myClubList` 읽기의 footprint(`ClubNotice`, `ClubActivity`)를 모르면 소용없다. 이 사례는 읽기 쪽 footprint가 M2의 *필수 절반*임을 보여 준다.

### 3-5. DD-01 canonical과의 정합

C.3-2 "SDK의 캐시 키는 읽기의 canonical 형태에서 만든다"는 DD-01의 canonical 정리와 의미가 다르다. DD-01의 canonical은 "같은 의미의 요청(중첩 where와 관계 필터, 저장된 조회와 원형)이 하나의 형태로 정리되어 같은 정책을 받는다"는 **서버 내부 수단**이다(`DD-01:158`). 정책·스키마를 아는 정리를 클라이언트가 똑같이 구현하면 이중 구현이다(AIP가 없애려는 바로 그것). 현실적 선택은 (가) SDK가 호출자가 쓴 요청을 결정적으로 직렬화한 값을 키로 쓰고 의미가 같은 요청의 중복 캐시를 허용하거나, (나) 서버가 응답에 canonical 키를 실어 주고 SDK는 그것으로 *저장 후* 공유한다. 둘 다 DD-08(요청 형식)의 직렬화 규칙과 "응답 형식은 후속 문서"(`DD-08:5`)에 종속된다. DD-11은 이 종속을 표시하지 않았다.

### 3-6. 그 밖의 불일치·누락

- **범위 자기모순.** 4행은 범위에서 "실시간 구독(서버 푸시), 낙관적 업데이트, 오프라인은 후속"이라 했는데, 정작 C의 M3와 F1이 실시간을 결정에 올린다. 또 낙관적 업데이트는 historical application evidence (retired; not current proof)가 이미 두 곳에서 쓴다(`setQueryData`, 1장). 범위 밖이라면 M2와 어떻게 공존하는지(손으로 고친 캐시를 변경 집합이 덮는 순서) 최소한 한 줄이 필요하다.
- **DD-01 층 2의 위치.** DD-01은 "조합 결과 캐시 무효화와 실시간 동기화 범위(T13)"를 *필요해질 때 가장 단순한 것부터* 하는 층 2에 뒀다(`DD-01:C.3 층 2`). DD-11은 엔진 수집 + SDK 대조 + 의존 집합 공유를 가진 가장 *무거운* 안을 기본으로 삼았다. "가장 단순한 것부터"와 맞지 않는다. 4장의 C안(활성 읽기 전체 재조회)이 단순한 기준선이다.
- **DD-02 W-I8 재시도.** 같은 멱등 키로 재전송했을 때 재생된 응답이 같은 변경 집합을 싣는지가 정해져야 한다. 안 싣는다면 첫 응답을 못 받은 클라이언트는 영원히 무효화하지 못한다.
- **자기 쓰기 읽기 일관성.** 무효화 뒤 재조회가 방금 커밋한 쓰기를 반드시 보는가(읽기 복제본, 지연). DD-06 배포에서 단일 DB로 시작한다면 문제 없으나 문서에 한 줄 필요.
- **다른 탭·기기.** F1 (가)의 "내가 한 쓰기의 결과만 내 화면에" 에서 "내 화면"이 같은 사용자의 다른 탭인가. 한 탭에서 쓰면 다른 탭은 낡는다. 사소하지만 (가)의 문장을 정확히 해야 한다.

### 3-7. PRINCIPLES.md §4 관문 점검

| 관문 | DD-11이 답했나 | 평가 |
|---|---|---|
| 1 원칙·긴장 | D 표가 이중 유지보수·통합 개발 체계·서버 최종 통제·AI First를 짚음 | 긴장 쪽은 빈약: "작동 모델: 호출자가 표현" 대 "SDK가 알아서"의 긴장, "JS/Python 생태계" 긴장(React Query 대체)을 D 표에 안 적음 |
| 2 호출자 표현 범위 | 답 없음 | M2는 호출자가 *무효화를 표현하지 않게* 한다. 표현을 잃는 지점(시간 경과, 외부 변경, 수동 재조회)에 탈출구가 필요한데 없음 |
| 3 서버 쪽 작성 | "엔진에 변경 집합 수집, SDK에 대조" | 앱 개발자의 서버 작성은 늘지 않는다고 했으나 확장 동작이 건드리는 리소스를 선언해야 한다면 늘어난다(3-2). 확인 필요 |
| 4 서버 최종 권한 | C.3-1 | 노출 규칙의 상세는 3-3 |
| 5 JS/Python 사용성 | 이탈 방지 점검 한 줄 "확인 필요" | historical application evidence (retired; not current proof)는 React Query. SDK가 자체 캐시를 갖는지, React Query 어댑터인지 정하지 않으면 5번이 비어 있음 |
| 6 같은 의도 여러 방식 | 답 없음 | M2 자동 무효화, 수동 `invalidate`, `setQueryData`가 병존하면 한 의도 세 구조. 규칙 필요 |
| 7 수단을 목적처럼? | 답 없음 | 변경 집합 포맷(`changed[]`)이 목적이 되지 않게 읽기 의존 집합과 한 쌍으로 설계 |
| 8 창시자 결정 임의 확정 | "SDK가 있다"를 전제 | 인계 의제 14는 "프론트엔드 라이브러리까지 포함하는 통합 개발 체계를 **지향**"이며 상태 "미확정"(`founder-intent-handoff:691~710`). 전제로 적고 F를 달아야 함 |

---

## 4. 대안 비판

### 4-1. M1/M2/M3는 같은 축의 대안이 아니다

M1은 *누가 정하나*(사람), M2·M3는 *변경 정보를 어떻게 전달하나*다. M2와 M3는 같은 "변경 태그"를 서로 다른 채널로 보내는 것이다. M2는 *쓰기 응답*이라는 채널이고, M3는 *구독 푸시*라는 채널이다. 진짜 설계는 "변경 정보의 형식과 의존 집합의 형식"이고, 채널은 후속으로 붙일 수 있다. 문서가 M2·M3를 병렬 선택지로 놓은 탓에 F1이 "형식이 다른 두 안"처럼 읽힌다. 또 C.2의 M3 열이 M2와 거의 같은 이유는(정확도·구현 "M2 + ...") 이를 증명한다. 형식을 공통으로 만들면 M3는 M2에 "구독 연결 + 팬아웃"만 더한 것이고 F1은 *형식 결정이 아닌 채널 추가 시점*의 질문이 된다.

### 4-2. 빠진 대안

| | 내용 | 장점 | 단점 |
|---|---|---|---|
| **A. 재검증(조건부 재조회)** | 읽기 응답에 서버가 검증 값(결과 해시 또는 의존 집합 버전)을 싣는다. 쓰기 뒤 SDK가 활성 읽기에 조건부 요청을 보내 변하지 않았으면 본문 없이 응답 | 변경 집합 노출 없음(I5). viewer 값·파생 값·연쇄·확장·repair 모두 서버가 알아서 포함. 시간 경과도 `validUntil`로 같은 장치. PoC 구독이 이미 "재실행 + 비교"(`subscribe.rs:430~455`) | 왕복 증가, 서버가 질의를 돌리거나 버전을 유지해야 함. 버전 카운터는 숨은 행 오라클(3-3의 7) |
| **B. 리소스+파티션 태그** | 읽기 응답에 의존 `tags`(예: `FinancialRecord@club_1`), 쓰기 응답에 `invalidates` 태그. 행·필드 대조 없음 | M2를 *정확한 하한*에서 시작. 서버가 계산하므로 viewer 의존·연쇄가 포함됨. 열린 리소스 이름만 노출하면 I5 | 과잉 무효화(쓰기 한 건에 그 리소스 목록 전체). 파티션 키 설계(테넌트) 필요 |
| **C. 활성 읽기 전체 재조회** | 쓰기 성공 뒤 화면에 떠 있는 읽기를 전부 다시 가져옴 | 정보 노출 0, 구현 최소, 빠짐 0(시간 경과 제외), 이중 유지보수 0 | 불필요 왕복. 활성 읽기 수가 작은 화면에서는 현실적일 수 있음(확인 못함: historical application evidence (retired; not current proof) 화면당 활성 쿼리 수는 이번에 세지 않음) |
| **D. 쓰기가 다시 읽기를 함께 반환** | 쓰기 호출에 "끝나고 이 읽기를 돌려 줘"를 붙임 | historical application evidence (retired; not current proof)가 이미 한다(`api/member/api.ts:132~150`이 갱신된 `ClubMemberListRes`를 반환). 왕복 1회 | 읽기 하나만. 다른 화면 캐시는 못 고침. DD-01 "읽기에 딸린 쓰기"의 역방향이라 DD-01·02에 새 요구를 만든다 |
| **E. 수동 탈출구만 표준화** | `aip.refetch(readHandle)`를 타입 있는 핸들로 제공 | M1의 키 문자열 오류는 사라지고, 판단은 남는다 | 이중 유지보수는 그대로(DD-11이 지우려는 목적 미달) |

**추천 방향(8장에 반복):** B를 기본 형식으로 하고 읽기에도 같은 태그를 실어 정확도의 양쪽 절반을 서버가 책임지게 한다. 안전 우선 시기에는 C를 기준선으로 병행(태그가 비었거나 불확실할 때 폴백). A는 시간 경과·반응이 만든 변경·확장 우회의 보완으로 `validUntil`만 먼저 둔다.

### 4-3. M2의 이중 유지보수 감소 주장 점검

문서는 "프론트의 무효화 34곳이 사라진다"(124행)고 했다. 반대 방향 비용을 같은 표로 세면 다음과 같다.
- 사라지는 것: 훅 26개의 `onSuccess` 무효화 코드 33줄(+ 컴포넌트 1줄). historical application evidence (retired; not current proof) 2장 표의 1·2·7·11·15·19·20·22·24 등.
- 안 사라지는 것: 시간 경과(17번, `Recruitment.isRecruiting`), 반응이 만든 변경(6·12·18번의 알림), `setQueryData` 직접 갱신 2곳, 로컬 state 복제(26번), 컴포넌트 직접 호출 쓰기(9·25번)는 *SDK 캐시로 옮겨야만* 무효화 대상이 됨.
- 새로 생기는 것: 서버의 변경 집합 수집(DB 수준 또는 엔진 수준), 읽기의 의존 집합, 노출 규칙 필터, SDK의 대조기와 캐시 키 직렬화, 행위자 전환 시 캐시 폐기.
- **순감소 여부는 이 상태로 단정 불가.** DD-02의 이탈 방지가 이미 "순감소를 단정하지 않는다"고 쓴 것과 같은 기준을 DD-11에도 적용해야 한다. 이탈 방지 점검의 "예. 프론트의 무효화 34곳이 사라진다"는 **"조건부 예"**로 낮춰야 한다.

---

## 5. F1이 창시자 질문이 맞는지

**판정: 창시자 질문이 될 자격은 있으나 현재 문장으로는 답하기 어렵고, 지금 막혀 있는 결정도 아니다.**

1. **사용자 경험 질문이라 자격은 있다.** 운영 규칙 F는 "제품 철학이나 사용자 경험에 영향을 미치는 선택만" 묻는다. 남의 변경이 화면에 언제 보이는가는 사용자 경험이다. 또 실시간을 고르면 DD-06이 말한 상시 프로세스가 필요해져 배포 선택(DD-06 F1 서버리스 여부, `DD-06:126`)과 엮인다. 이 연결은 DD-11에 적혀 있지 않다.
2. **그러나 근거가 없다.** historical application evidence (retired; not current proof)에는 실시간 데이터 화면이 없다. 백엔드 `src/main`에 WebSocket·SSE 사용이 없고(`grep -rnlE "WebSocket|SseEmitter|SimpMessaging|@EnableWebSocket"` 결과 없음), 프론트에도 `refetchInterval`·`WebSocket`·`EventSource`가 없다(`setInterval` 5곳은 `dayFloatinBar.tsx:35` 등 UI 타이머로 보이나 각 파일 목적은 확인 못함). 문서는 "실시간이 필요한 화면은 E1로 찾는다"(110행)고 했지만 **E1은 무효화 호출 대 서버 변경 대조이므로 실시간 필요를 찾아낼 수 없다**. 근거가 필요하면 별도 실험(화면 목록에서 "여러 사람이 같은 데이터를 동시에 열어 두는" 화면 찾기)이 필요하다.
3. **비전문가가 답하기 어려운 문장이다.** "자동으로 반영", "화면을 다시 열거나 새로고침할 때"는 몇 초 안에인지, 어떤 화면에서인지 정하지 않았다. (가)의 설명도 부정확하다. 지금 historical application evidence (retired; not current proof)에서 다른 사람의 변경이 보이는 시점은 React Query의 `staleTime`과 재마운트에 달려 있어 새로고침 없이도 보이는 경우가 있다(전역 60초, `providers/QueryClientProvider.tsx:19`). 창시자가 "새로고침해야 보이는 화면"을 상상하고 (가)를 고르면 실제 동작과 달라질 수 있다.
4. **중간 선택지가 빠졌다.** "화면이 열려 있는 동안 몇십 초마다 다시 가져오기"(주기적 재조회)가 (가)와 (나) 사이에 있다. 비용은 거의 없다.
5. **형식이 같다면 지금 안 물어도 된다.** 4-1처럼 변경 정보의 형식을 하나로 두면 M3는 *채널 추가*이고 기본값 (가)를 그대로 두고 화면 요구가 생길 때 열면 된다. 즉 F1은 "지금 필요한 제품 결정"이 아니라 "미룰 수 있는 범위 질문"이다. 에이전트가 기본값 (가)로 가고 근거를 달아 제안하는 쪽이 운영 규칙의 "내부 구현 세부 사항은 근거를 제시한 뒤 기술적으로 제안"에 맞다.

**수정안.** F1을 지금 묻는다면 historical application evidence (retired; not current proof)의 실제 화면으로 바꾼다. 예: "운영진 두 명이 같은 지원자 목록을 열어 두었습니다. 한 명이 한 지원자를 승인했을 때, 다른 운영진의 화면은 (가) 그 사람이 화면을 다시 열 때까지 그대로여도 된다 (나) 몇십 초 안에 저절로 바뀌어야 한다 (다) 즉시 바뀌어야 한다." 지원자 목록은 2장 23번에 있는 실제 화면이다. 기본값은 (가), 에이전트 근거는 "historical application evidence (retired; not current proof)에 실시간 화면이 없음(위 2번)".

**더 중요한, 아직 묻지 않은 질문 후보 하나(필수 아님, 확정 아님).** "AIP가 프론트 캐시까지 직접 제공해야 하는가, 아니면 historical application evidence (retired; not current proof)가 이미 쓰는 React Query 같은 도구와 연결하는 어댑터면 되는가." 이것은 인계 의제 14의 "프론트엔드 라이브러리와 통신 규약까지 포함하는 통합 개발 체계"를 어느 범위로 읽는지에 걸린다. 1장 근거(읽기 상당수가 이미 React Query 밖)를 보면 어느 쪽이든 historical application evidence (retired; not current proof) 이전 비용이 다르다. 비전문가에게는 "지금 앱이 쓰는 도구 위에서 돕는 것인가, 새 도구로 바꾸게 하는 것인가"로 풀어 쓸 수 있다.

---

## 6. 이탈 방지 점검 재평가

DD-11 120~129행의 점검을 같은 6문항으로 다시 쓴다.

| 질문 | DD-11의 답 | 재평가 | 이유 |
|---|---|---|---|
| 이중 유지보수를 줄이는가 | 예. 34곳이 사라진다 | **조건부 예** | 사라지는 것은 React Query를 쓰는 부분의 33줄이다(1장). 시간 경과, 반응이 만든 변경, 손으로 고친 캐시, 로컬 state 복제, 컴포넌트 직접 호출은 SDK 캐시로 옮겨야 대상이 된다. 대신 엔진·서버·SDK에 새 공통 코드가 생긴다 |
| 호출자 표현에 도움이 되는가 | 간접 | **부분. 탈출구 필요** | 무효화를 표현하지 않아도 되지만 "이 읽기는 N초마다 새로" 같은 신선도 표현이 없다. 시간 파생 값(`Recruitment.isRecruiting`, 2장 17번)에는 필요 |
| 서버가 최종 권한을 통제하는가 | 예 | **검증 필요** | 변경 집합과 의존 집합이 새로운 노출 면이다(3-3). DD-02 E3(공격 요청 모음)에 이 두 면을 추가해 통과해야 "예" |
| AI의 불필요한 선택을 줄이는가 | 예 | **조건부 예** | 무효화 판단은 사라지나, 자동이 못 잡는 경우에 수동 `invalidate`를 쓸지, 단위(리소스/행)를 어떻게 정할지가 새 선택이 된다. 단위는 한 값으로 고정해야 한다(P0-2) |
| JS/Python 생태계·사람 사용성 | 확인 필요 | **미결, 위험이 가장 큼** | 읽기 상당수가 React Query 밖이다(1장). 어댑터냐 자체 캐시냐에 따라 이전 비용이 갈린다 |
| 복잡성을 옮기기만 했나 | 엔진·SDK에 생기고 앱마다 반복되던 무효화는 사라진다 | **흡수에 가깝지만 총비용 미측정** | 반복되던 지식이 공통 한 곳으로 모이는 점은 흡수다. 다만 생기는 곳이 둘이 아니라 셋(엔진 변경 수집, 서버 의존 집합, SDK 대조·키·행위자 전환)이고 DD-01 층 2가 "가장 단순한 것부터"라 한 것과 어긋난다 |

**중대한 충돌 표시 의무**(운영 규칙 "어느 항목이든 중대한 충돌이 있으면 명시"): DD-10 VV-5와의 충돌(3-1)은 중대하다. DD-11 어디에도 언급이 없어 "숨긴 충돌"에 해당한다.

---

## 7. 수정 제안

### P0 (고치지 않으면 DD-11이 틀리거나 다른 DD와 충돌)

| # | 제안 | 근거 |
|---|---|---|
| P0-1 | **DD-10 VV-5를 정면으로 다룬다.** 관련 목록에 DD-10 추가. "viewer 값이 든 읽기의 캐시·무효화"를 C.3에 항목으로 넣고, VV-5의 "T13 전에는 캐시하지 않는다"를 *어떤 조건에서 푸는가*(캐시 키에 행위자 포함, 행위자 전환 시 폐기, 읽기 의존 집합에 viewer 식의 리소스 포함)로 닫는다 | 3-1 |
| P0-2 | **읽기 쪽 의존 집합(footprint)을 M2의 필수 절반으로 설계한다.** 쓰기 응답의 `changed`만으로는 파생 읽기(2장 8·9번 `myClubList`, 잔액)와 viewer 값(`isBookmarked`)을 못 맞힌다. 읽기 응답에 서버가 계산한 의존 태그를 싣고, 단위는 **리소스+파티션 키**를 정확한 하한으로 정한다 | 3-1, 3-4 |
| P0-3 | **C.3-4를 뒤집는다.** "행 단위로 시작해도 정확성은 같다"는 삭제. 행·필드 단위는 *id로 읽는 상세 읽기에 한한 선택적 최적화*로 강등. 생성·필터 진입·정렬 이동·집계는 리소스+파티션 단위가 하한 | 3-4 |
| P0-4 | **B.3 예시에서 `Club.balance` 변경을 제거한다.** 변경 집합은 `FinancialRecord`만, 잔액 읽기가 `FinancialRecord`에 의존한다는 사실은 읽기 쪽 태그가 책임진다 | 3-4, `FinancialRecordService.java:42` |
| P0-5 | **PoC 선례를 정정한다.** C.2 71행·E3의 `writes.rs`는 변경 집합 수집기가 아니라 절대/증분 필드 정적 분석(버전 트리거용)이다(`writes.rs:1~5`). 실제 선례는 테이블 단위 문장 트리거와 NOTIFY(`aip-pg/src/plan/subscribe.rs:73~91`)와 구독의 `reads`(`:20`), 구독자 권한 재실행 후 비교(`subscribe.rs:430~455`)다. `writes.rs`는 "불확실한 결과에서 capability가 건드릴 수 있는 리소스 집합"을 얻는 용도로 재분류 | 1장 1-8 |
| P0-6 | **M2의 정확도 주장에 적용 조건표를 붙인다**(3-2). "불변식·전이·연쇄 삭제로 바뀐 것까지 포함 가능"은 동기 경로(엔진이 실행하는 표준 쓰기, 선언된 연쇄·repair)에서만 참이고, 반응·outbox, 시간 경과, 불확실한 결과, 확장이 DB를 우회할 수 있는 구성(DD-06 F2 (나))에서는 보장이 없다고 쓴다. DD-06 F2와 DD-02 W-I7·W-I8에 종속됨을 관련 항목에 추가 | 3-2 |
| P0-7 | **이탈 방지 점검을 조건부로 고친다.** 1번 "조건부 예", 3번 "검증 필요", 4번 "조건부 예", 5번 "미결". DD-02 이탈 방지 점검이 이미 쓴 기준("순감소를 단정하지 않는다")을 적용 | 6장 |
| P0-8 | **범위 문장을 맞춘다.** 4행의 "실시간 구독, 낙관적 업데이트는 후속"이 C의 M3, F1과 모순. M3는 "채널 추가"로 서술을 바꾸고(4-1), 낙관적 업데이트는 `setQueryData` 2곳과 어떻게 공존하는지 한 줄 | 3-6 |

### P1 (결정 품질을 높임. 같은 라운드에 반영 권장)

| # | 제안 | 근거 |
|---|---|---|
| P1-1 | **변경 정보 형식과 채널을 분리해 서술**한다. M2는 응답 채널, M3는 구독 채널. 형식(태그)은 하나. M3는 변경 집합 푸시가 아니라 PoC처럼 구독자 권한으로 재실행해 값이 다를 때만 보내는 방식으로 쓴다(`subscribe.rs:8~11`) | 4-1, 3-3의 6 |
| P1-2 | **노출 규칙을 구체화**한다. 응답과 읽기 태그에는 행위자가 열람 가능한 리소스 이름과 파티션 키만. 필드 이름은 열람 가능한 필드만. 행 id는 같은 행위자가 이미 볼 수 있는 상세 읽기에 한해서만. bulk의 개수·U7 항목 결과는 정책 필터 이후 값. 쓰기 후 정책으로 볼 수 없게 된 행은 "무언가 바뀜" 처리 | 3-3 |
| P1-3 | **대안 목록에 빠진 안을 넣는다**: 4-2의 A(재검증), B(리소스+파티션 태그), C(활성 읽기 전체 재조회), D(쓰기가 읽기를 함께 반환). 특히 C를 "가장 단순한 기준선"으로 놓고 B가 C보다 얼마나 이득인지 따진다 | 4장, DD-01 층 2 |
| P1-4 | **E를 고친다.** E1은 이번 대조로 대체(26개 쓰기 경로 중 7개 빠짐, 1개 과잉, 2장). E2는 "historical application evidence (retired; not current proof) 쓰기 API 약 70곳(`api/`의 post/put/patch/delete 71행)을 DD-02 E1 분류(표준 쓰기/transfer/확장)에 맞추고 *분류별로 변경 정보를 엔진이 아는가*"로 재정의(연쇄 13·25번, 반응 6·12·18번을 필수 사례로). E3는 `writes.rs`가 아니라 `subscribe.rs`의 트리거·`reads` 추출 재사용성으로. 신규 E4: 2장의 빠짐 7건이 B(태그)로 잡히는지 표로 확인. 신규 E5: 3-3의 노출 경로 7개에 공격 시나리오(DD-02 E3와 합침). 신규 E6: historical application evidence (retired; not current proof) 화면당 활성 `useQuery` 수 세기(C안 타당성) | 1~4장 |
| P1-5 | **종속을 명시**: DD-06 F2(확장의 DB 접근), DD-08 후속 응답 형식, DD-02 W-I8(재생 응답에 변경 정보 포함 여부), DD-10 VV-5·VV-6 | 3-1, 3-2, 3-5 |
| P1-6 | **F1을 historical application evidence (retired; not current proof) 실제 화면 문장으로 교체**하고 중간 선택지(주기적 재조회)를 추가. 근거는 "historical application evidence (retired; not current proof)에 실시간 화면이 없음". 선택적으로 "AIP가 캐시를 직접 제공할지, 기존 도구의 어댑터일지" 질문 후보를 올림(5장) | 5장 |
| P1-7 | **캐시 키는 클라이언트가 결정적으로 직렬화한 요청**으로 하고 서버 canonical을 클라이언트에 복제하지 않는다고 적는다. 의미 동등성 중복은 허용 | 3-5 |

### P2 (후속 가능)

| # | 제안 |
|---|---|
| P2-1 | 읽기 응답에 `validUntil` 또는 재검증 주기를 두는 장치를 설계(시간 파생 값). `Recruitment.getRecruitmentStatusType()`(`Recruitment.java:112~120`)이 대표 사례 |
| P2-2 | 불확실한 결과(응답 없음)에서는 해당 capability의 정적 영향 집합으로 보수적 무효화 |
| P2-3 | 행위자 전환(로그아웃, 대리 접속, 만료) 시 캐시 폐기 규칙, 다중 탭 동기화 |
| P2-4 | React Query 어댑터 시험 구현 하나(`invalidateQueries` 대신 태그 기반 `queryKey` 매핑). 어댑터가 가능하면 5번 질문의 위험이 크게 준다 |
| P2-5 | 버전 토큰 대안(4-2의 A)의 숨은 행 오라클 평가 |
| P2-6 | 낙관적 업데이트(`setQueryData`)를 표준 쓰기의 결과 예측으로 자동화할 수 있는지(T13 표 "낙관적 업데이트") |

---

## 8. 결론과 추천

**방향은 맞고 형식이 덜 익었다.** 서버가 아는 변경 지식을 프론트가 손으로 다시 적지 않게 하자는 DD-11의 목표는 PRINCIPLES §2의 존재 목적(이중 유지보수 최소화)과 의제 14의 "통합 개발 체계"에 맞는다. historical application evidence (retired; not current proof) 코드도 M1의 실패를 확인해 준다. 확인한 26개 쓰기 경로 중 7개에서 낡은 읽기가 생기고, 1개는 과잉 무효화다(2장). 프론트가 서버의 파생 상태를 재구현하는 곳(`"CLOSED"` 직접 대입, 북마크 로컬 복제)도 나왔다.

**그러나 초안의 M2는 지금 상태로 추천하기 어렵다.** 이유 셋.
1. DD-10 VV-5가 "T13 전에는 viewer 값 캐시를 쓰지 않는다"고 걸어 둔 조건을 DD-11이 닫지 않았다. 그리고 viewer 값과 파생 값은 쓰기의 변경 집합만으로는 맞히지 못하고, **읽기가 의존하는 리소스 집합(읽기 쪽 footprint)**이 있어야 맞다. 문서는 쓰기 쪽만 설계했다.
2. "행 단위로 시작해도 정확성은 같다"는 틀렸고(생성이 닿지 않는다), `Club.balance` 예시와 `writes.rs` 선례는 사실과 다르다.
3. 정확도 주장이 동기 경로에서만 참인데 조건 없이 쓰였다. 반응·outbox, 시간 경과, 불확실한 결과, 확장 우회 구성은 별도 장치가 필요하다.

**추천.**
- 결정 상태는 **미결정 유지**. 창시자에게 바로 올릴 새 결정은 없다.
- 설계 방향은 **B(리소스+파티션 태그를 쓰기 응답과 읽기 응답 양쪽에 서버가 계산해 싣는 방식)를 기본, C(활성 읽기 전체 재조회)를 폴백·기준선, 시간·반응은 `validUntil`**로 수정한다. 행·필드 단위, 구독 푸시는 후속 최적화로 둔다.
- F1은 historical application evidence (retired; not current proof) 실제 화면 문장으로 바꾸고 기본값 (가)로 비차단 처리한다. 창시자 질문으로 가치가 더 큰 것은 "AIP가 프론트 캐시를 직접 제공하나, 기존 도구의 어댑터인가"이며 필수는 아니다(5장).
- 다음 라운드 전에 P0-1~P0-8을 반영하고 E4(빠짐 7건이 태그로 잡히는지)를 돌려 B의 실효를 숫자로 확인한다.

**확인 못함(이번 검토의 한계).** (1) `ApplyFormService`와 임시 지원 목록 DTO의 필드를 읽지 않아 2장 5·21번은 판정 보류. (2) 알림 리스너가 응답 직렬화 전에 끝나는지(3-2) 스프링 설정 미확인. (3) 로그아웃 시 React Query 캐시 폐기 여부, 화면당 활성 쿼리 수. (4) `setInterval` 5곳의 목적. (5) PoC에서 문장 트리거 외에 행 단위 변경 캡처가 있는지는 `aip-pg`·`aip-runtime` 전체를 훑지 않음(확인한 범위는 `subscribe.rs`, `plan/subscribe.rs`, `writes.rs`).
