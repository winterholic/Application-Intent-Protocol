# FINAL-16 독립 구현자 시험: 세트 1 (FacilityOps)

요구사항과 수용 시험은 저장소 밖(`/Volumes/Backup/projects/aip/final16-hidden/`)에 둔다. 세트 2는 개선 후 재검증 전까지 어떤 작업자에게도 노출하지 않는다.

## 조건

| 항목 | 값 |
| --- | --- |
| 구현자 | 새 에이전트(Sonnet, high). 기존 포팅 코드·정답 구현·수용 시험 비공개 |
| 허용 입력 | `set1/REQUIREMENTS.md`, AIP 공개 문서(README, product/*.md, spec/, examples, product/python, TS SDK 런타임), CLI 출력 |
| 금지 입력 | plan-docs, porting, verification, docs, prototype, spikes·crates 소스, .github, 수용 시험 |
| AIP 바이너리 | main 6c2cb8af 무렵 debug 빌드(`aip 1.0.0`) |
| 수용 시험 작성자 | Track F(구현자와 분리), 참조 구현으로 자기모순 없음·변이 검출 확인 |

## 1단계 결과

| 지표 | 값 |
| --- | --- |
| 기능 통과율 | 첫 실행 29/30(실패 P1-30 "재시도 대기가 다른 요청을 막지 않는다"), 재실행 30/30. P1-30은 간헐 실패 |
| 개발 시간 | 2026-12-27T06:22:40Z 착수, 약 38.7분(에이전트 실행 2,320초) |
| 토큰 | 서브에이전트 합계 124,039(입출력 구분 없음) |
| 수정 횟수 | 자체 시험 기준 실패 후 수정 7회(수용 시험은 보지 못함) |
| 코드량 | AIP 정의 617줄(.aip 587 + service.json 30), Node 확장 696줄, **우회 코드 476줄**(REST 게이트웨이·스크립트), 자체 시험 642줄 |
| 반복 코드량 | 미측정 |
| 운영 복잡성 | PostgreSQL 1, `aip service serve` 1, 게이트웨이 Node 프로세스 1(serve를 자식으로 띄움), 설정 파일 1(service.json), 기동 명령 2(setup, start) |

## 통과를 AIP 성공으로 셀 수 없는 부분

수용 시험 통과는 "AIP + 우회 코드"의 결과다. 다음은 AIP 제품 경로가 아니라 구현자가 만든 게이트웨이가 했다.

- REST 경로·오류 모양 변환과 `X-User-Id`/`test-<id>`/RS256 인증 수용(AIP wire와 요구 계약이 다름; 체크리스트 HTTP-01/02가 외부 게이트웨이 조합으로 종결된 범위와 같다)
- `/test/reset`(DB 직접 비움), `/test/clock`, `/test/tick`
- 시간 경과 전이(AIP에 스케줄러가 없어 요청 전에 `tick` 전이를 호출)
- 알림 외부 전달(재시도 간격 k×200ms, 메시지 id 키, loopback HTTP를 관리형 `ctx.http.call`로 표현하지 못함)
- BMS 서명 검증(웹훅 수신 응답 모양이 계약과 다름)

AIP로 구현한 것: 업무 규칙·상태 전이·권한 검사 대부분(정의 + 확장), 예약 겹침 방지(DB 유일 제약 리소스, 동시 10건 중 1건 성공), 멱등 키, 트랜잭션.

## 구현자가 보고한 AIP 결함·공백

`final16-set1-notes.md` 4절의 11건. 검증과 처리는 [FINAL-16-gap-fixes](FINAL-16-gap-fixes.md)(Track I)에서 한다. 요지: 읽기 확장 실패 cause 없음, `access` 누락이 정적 검사에 안 잡힘, 확장이 호출자 신원을 모름(그래서 리소스를 넓게 읽기 허용하고 가시성을 코드로 처리 — 보안상 불리), 확장 호출마다 worker 기동 140~170ms, 쓰기 확장 호출 20회 상한, `ctx.http.call` 재시도·키·HTTPS 고정, TS SDK를 공개 문서에서 찾지 못함, 이름 충돌·예약어 규칙 미문서화.

## 2단계

CR-1을 2026-12-27에 전달했다. 결과는 이 문서에 이어서 기록한다.
