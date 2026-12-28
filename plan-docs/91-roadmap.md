# 91. 설계 진행 순서

> Repository purification note: historical application-specific references were retired. Retained assertions describe historical design or evidence at the old revision, not current independent acceptance.

> 현재 기준: [통합 지침](sources/founder-integrated-directive-2026-10-03.md). 승인된 목적을 기술 검증으로 구체화한다. 과거 Q0/Q3/Q5 자료 대기를 현재 선행조건으로 사용하지 않는다.

## 현재 진행 순서

| 순서 | 작업 | 근거·결과 |
|---|---|---|
| 1 | 의도·결정 재분류·code 사실 대조 | A/B, DD·topics 최신 기준 연결 |
| 2 | 같은 시나리오의 문법·DX·반례 제안 | C/D/E, 독립 대조 기록 |
| 3 | 작은 문서 구조 점검 | E V0. 내용 승인/실행 검증과 별개 |
| 4 | 완전한 의미 fixture·추출 prototype | E V1. enum·predicate·집계 scope·metadata 포함. 2026-10-04 [실행](alignment/V1-semantic-fixture-results.md), Codex r1·r2 반영 |
| 5 | 조합 read+표준 write vertical slice | E V2/V3. 정상·악성·동시성·비용 실패. 2026-10-04 [V2](alignment/V2-caller-read-results.md)·[V3](alignment/V3-standard-write-results.md) 단일 전이·승인 W0/W1/W2·위임 비교 실행 |
| 6 | 공식 host worker·외부효과·SDK 동기화 | E [V4](alignment/V4-official-extension-results.md)·[V5](alignment/V5-sdk-results.md) 실행. [V6](alignment/V6-transport-results.md)·[V9](alignment/V9-cache-lifetime-results.md)·[V10](alignment/V10-session-recovery-results.md) 전송·수명·복구 실행. 선택적 검사 분리는 [V11](alignment/V11-optional-checks-results.md). 생성 타입/HTTP·캐시 연결은 [V12](alignment/V12-typed-transport-results.md), 큰 Id 비교는 [V13 결과](alignment/V13-id-boundary-results.md), 공개 쓰기 타입 연결은 [V14 결과](alignment/V14-typed-apply-results.md), 공개 필터와 prefix 실행은 [V15 결과](alignment/V15-filter-value-results.md). 설치부터 정의 변경까지의 프로토타입 조립과 공식 확장 통합은 남음 |
| 7 | 기술 결과를 바탕으로 남은 제품 선택 제시 | 90-open-questions. 이미 확인된 기준 재질문 금지 |
| 8 | 구현 단계·재사용 범위 제안 | 검증 근거가 있는 부분부터. 대규모 구현은 이번 문서 요청으로 착수하지 않음 |

실험의 구체 범위·통과 조건은 [E §4](alignment/E-technical-risks.md#4-작은-실험의-선후-관계)에만 관리한다. 추출기/IR부터 커지는 것을 막기 위해 모집 카드·알림 읽음·업무 승인에 대한 반복 감소와 안전성을 같이 확인한다.

## 이전 진행 순서

아래 계획은 이전 질문/승인 대기를 전제로 쓴 이력이다. 새 질문이 답변됐다는 이유로 이 표의 모든 기술 설계가 승인되지는 않는다.

<details>
<summary>초안 v0 단계와 의존 관계 보기</summary>

> 상태: 초안 v0 (2026-10-03). 구현 순서가 아니라 설계 문서를 완성하는 순서다. 앞 단계의 결정이 뒤 단계의 선택지를 바꾼다.

## 0. 진행 현황 (2026-10-03 저녁)

결정 문서는 `decisions/`로 옮겨 진행 중이다. 단계 표의 T 문서 대신 아래 결정 문서가 현재 기준이다.

| 단계(아래 §2) | 결정 문서 | 상태 |
|---|---|---|
| 3 호출자 모델 | DD-01(읽기), DD-02(쓰기), DD-03(실행 시점), DD-07(일괄), DD-09(읽기 집계), DD-10(보는 사람 기준 값) | 에이전트 합의, 창시자 답 대기 |
| 4 작성 방식·자연어 | DD-04, DD-05 | 에이전트 합의, 창시자 답·원본 자료 대기 |
| 5 엔진·확장 | DD-06 | 에이전트 합의, 창시자 답 대기 |
| 6 프로토콜 | DD-08(요청 형식) | 에이전트 합의(창시자 질문 없음). 응답 형식·인증·구독은 후속 |
| 8 마이그레이션·프론트 동기화 | DD-12, DD-11 | DD-12 합의, DD-11 토론 중 |
| 7 IR·데이터 계층 | (DD-01·03·04에 흩어져 반영) | DB 범위 Q9 대기 |

## 1. 의존 관계

```
Q0 원칙 원문 ─┐
              ├─▶ T01 호출자 모델 ─┬─▶ T06 프로토콜 ─┬─▶ T13 프론트 동기화
Q5 자연어 의미 │                    ├─▶ T07 보안       │
              │                    ├─▶ T10 데이터     └─▶ T12 마이그레이션
              └─▶ T02 작성 방식 ───┼─▶ T04 자연어 문법화
                                   ├─▶ T03 엔진 형태 ─▶ T09 확장
                                   └─▶ T08 IR (T01, T02, T03 뒤)
T05 SPR: T01, T02 결정이 나면 경계가 정해진다
T11 트랜잭션: T01(조합 쓰기 여부), T09(확장 트랜잭션) 뒤
```

## 2. 단계

| 단계 | 할 일 | 산출물 | 필요한 창시자 입력 |
|---|---|---|---|
| 1 | plan-docs 초안 검토, 원칙 원문 확인 | 00~05 문서 "검토 중" | Q0, 이 초안에 대한 의견 |
| 2 | historical application evidence (retired; not current proof) 호출 분류 실험 | T01 §7 결과표, T07 위협 모델 결과 | Q1-c 착수 여부 |
| 3 | 호출자 모델 결정 | T01 승인 | Q1 |
| 4 | 작성 방식과 자연어 문법화 | T02, T04 승인 | Q2, Q3, Q5 |
| 5 | 엔진 형태와 확장 | T03, T09 승인 | Q4, Q7 |
| 6 | 프로토콜, SPR, 보안 상세 | T05, T06, T07 승인 | Q6 |
| 7 | IR 필요성 재판단, 데이터 계층 | T08, T10 승인 | Q9 |
| 8 | 트랜잭션, 마이그레이션, 프론트 동기화 | T11, T12, T13 승인 | |
| 9 | 기존 PoC 처분 | crate별 유지·수정·폐기 표(`04-current-state.md` §4 확정판) | 승인 |
| 10 | 구현 계획 | 승인된 설계 기준의 구현 단계 | 승인 |

## 3. 지금 바로 할 수 있는 것 (승인 불필요, 착수 여부만 확인)

- historical application evidence (retired; not current proof) 프론트 호출 115곳 × 백엔드 엔드포인트 159개 대응표 작성
- T07 위협 모델의 공격 요청 예시 구체화
- `04-current-state.md`의 미확인 사실 재확인(테스트 실행, historical application evidence (retired; not current proof) 줄 수의 테스트 포함 여부)

## 4. 후순위로 미룬 것

- 문서화 표준(목적별 문서 형식과 위치, Index → Contract → Implementation 탐색). 원문 §6 후속 합의. 자연어의 문법화(T04)와 구분해 별도 문서로 만든다.
- 옛 Open 항목 중 세부 기술 문제(OI-T*, OI-D*, OI-IR*, OI-TN*). 상위 결정 뒤에 해당 topics로 옮긴다.

## 변경 이력

- 2026-10-03 초안 v0

</details>

## 최신 변경 이력

- 2026-10-03 Q0/Q3/Q5 선행 대기 해제, A~E→작은 실행 검증→남은 제품 선택 순서로 갱신.
