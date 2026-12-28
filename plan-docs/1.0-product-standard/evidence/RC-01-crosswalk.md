# RC-01 / PHI-03 — 旧 기능 장부와 신규 수용 조건 대응표

기준: 5206910781c193a9772c6d438e0bfb54bc3f5286, FINAL-17 matrix의 원래 126개 행(후속 요약 중복 제외). 아래 연결은 기존 증거를 찾기 위한 의미별 대응이며 신규 수용 조건의 합격 판정이 아니다. 기존 행의 상태와 등급은 해당 시점의 역사적 값이다. FINAL-18의 후속 검증은 각 수용 조건에서 별도로 결합한다.

- 구 ID와 신 ID는 같은 문자열이어도 의미가 같다고 가정하지 않는다.
- 126/126 기존 행의 1차 대응을 기록했다. 각 행의 assertion/명령/실행 SHA 재검증 및 신규 조건과의 상세 대조는 남아 있다.
- 기존 앱 관련 내용은 다시 복제하지 않는다. 구 장부의 ID로만 연결한다.
- 등급 4/5/6/7은 확장·외부 구현·미검증·제외로 종결된 범위가 있다는 신호다. DONE 이월 금지. 기존 시험을 삭제할 근거도 아니다.
- 신규 ID에 기존 대응이 없으면 신규 요구 또는 횡단 요구로 분류한다. 아무 증거가 없는 상태에서 완료 처리하지 않는다.

| 기존 ID | 기존 상태 | 기존 등급 | 신규 ID (1차) |
| --- | --- | --- | --- |
| G-01 | DONE | 1 기본 경로 실검증 | PHI-01, RC-01 |
| G-02 | DONE | 1 기본 경로 실검증 | RC-02, RC-03 |
| G-03 | DONE | 1 기본 경로 실검증 | ARCH-01, ARCH-04, CLEAN-03 |
| G-04 | DONE | 6 구현됐으나 미검증 ⚠ | DX-03, RC-04 |
| G-05 | DONE | 1 기본 경로 실검증 | RC-02 |
| G-06 | DONE | 6 구현됐으나 미검증 ⚠ | BENCH-03, BENCH-04 |
| G-07 | DONE | 6 구현됐으나 미검증 ⚠ | PHI-02, RC-01, BENCH-04 |
| DATA-01 | DONE | 1 기본 경로 실검증 | DATA-03 |
| DATA-02 | DONE | 1 기본 경로 실검증 | DATA-03 |
| DATA-03 | DONE | 1 기본 경로 실검증 | DATA-03 |
| DATA-04 | DONE | 1 기본 경로 실검증 | DATA-03 |
| DATA-05 | DONE | 1 기본 경로 실검증 ⚠ | DATA-07, DATA-03 |
| DATA-06 | DONE | 1 기본 경로 실검증 | DATA-03, DATA-02 |
| DATA-07 | DONE | 1 기본 경로 실검증 | DATA-01, DATA-03 |
| DATA-08 | DONE | 1 기본 경로 실검증 | DATA-02 |
| DATA-09 | DONE | 1 기본 경로 실검증 | DATA-02 |
| DATA-10 | DONE | 1 기본 경로 실검증 | DATA-02 |
| DATA-11 | DONE | 1 기본 경로 실검증 | DATA-02 |
| DATA-12 | DONE | 1 기본 경로 실검증 | DATA-02 |
| DATA-13 | DONE | 1 기본 경로 실검증 | DATA-07 |
| DATA-14 | DONE | 1 기본 경로 실검증 | DATA-03 |
| DATA-15 | DONE | 7 의도적 제외 ⚠ | DATA-02, DATA-03, EXT-01 |
| DATA-16 | DONE | 1 기본 경로 실검증 | LANG-03, DATA-03, BIZ-01 |
| DATA-17 | DONE | 2 선택 기능 실검증 ⚠ | DATA-01, SDK-01 |
| DATA-18 | DONE | 2 선택 기능 실검증 ⚠ | DATA-01, SDK-01 |
| DATA-19 | DONE | 2 선택 기능 실검증 ⚠ | DATA-01, SDK-01 |
| DATA-20 | DONE | 1 기본 경로 실검증 | DATA-06, DATA-08 |
| DATA-21 | DONE | 1 기본 경로 실검증 | DATA-06 |
| DATA-22 | RESOLVED_BY_DESIGN | 7 의도적 제외 | CACHE-01, CACHE-02, CACHE-03 |
| DATA-23 | DONE | 1 기본 경로 실검증 | DATA-01, BIZ-03 |
| DATA-24 | DONE | 6 구현됐으나 미검증 ⚠ | AI-03, OPS-03 |
| SEC-01 | DONE | 1 기본 경로 실검증 | SEC-01, DATA-03 |
| SEC-02 | DONE | 2 선택 기능 실검증 | SEC-02, AUTH-01 |
| SEC-03 | DONE | 1 기본 경로 실검증 | SEC-01, DEFAULT-02 |
| SEC-04 | DONE | 1 기본 경로 실검증 | DATA-05, SEC-02 |
| SEC-05 | DONE | 1 기본 경로 실검증 | SEC-02, BIZ-04 |
| SEC-06 | DONE | 5 외부 앱 조합 필요 ⚠ | AUTH-04 |
| SEC-07 | DONE | 2 선택 기능 실검증 | SEC-02, AUTH-05 |
| SEC-08 | DONE | 1 기본 경로 실검증 | AUTH-01, AUTH-05 |
| SEC-09 | DONE | 2 선택 기능 실검증 | SEC-04 |
| SEC-10 | DONE | 3 특정 어댑터만 | SEC-04, INT-04 |
| SEC-11 | DONE | 1 기본 경로 실검증 | SEC-03, OPS-03 |
| SEC-12 | DONE | 1 기본 경로 실검증 | SEC-03, HTTP-03 |
| SEC-13 | DONE | 2 선택 기능 실검증 | AUTH-03, SEC-04 |
| SEC-14 | DONE | 2 선택 기능 실검증 | SEC-04 |
| EXEC-01 | DONE | 2 선택 기능 실검증 | EXT-01, SDK-03 |
| EXEC-02 | DONE | 2 선택 기능 실검증 | EXT-01, LANG-02 |
| EXEC-03 | DONE | 2 선택 기능 실검증 | EXT-01, DATA-04 |
| EXEC-04 | DONE | 1 기본 경로 실검증 | LANG-03, BIZ-01 |
| EXEC-05 | DONE | 4 확장으로 구현 가능 ⚠ | BIZ-01, BIZ-02 |
| EXEC-06 | DONE | 2 선택 기능 실검증 | BIZ-03, DEFAULT-02 |
| EXEC-07 | DONE | 7 의도적 제외 ⚠ | BIZ-04 |
| EXEC-08 | DONE | 2 선택 기능 실검증 | BIZ-03, LANG-02 |
| EXEC-09 | DONE | 2 선택 기능 실검증 | EXT-04, DEFAULT-02 |
| EXEC-10 | DONE | 7 의도적 제외 ⚠ | HTTP-03, ARCH-03 |
| EXEC-11 | DONE | 2 선택 기능 실검증 | EXT-02, EXT-03 |
| EXEC-12 | DONE | 2 선택 기능 실검증 | EXT-01, EXT-02 |
| JOB-01 | DONE | 2 선택 기능 실검증 | JOB-01, FLOW-01 |
| JOB-02 | DONE | 2 선택 기능 실검증 | FLOW-01 |
| JOB-03 | DONE | 2 선택 기능 실검증 | BIZ-02, FLOW-01 |
| JOB-04 | DONE | 2 선택 기능 실검증 | FLOW-01 |
| JOB-05 | DONE | 4 확장으로 구현 가능 ⚠ | FLOW-03 |
| JOB-06 | DONE | 4 확장으로 구현 가능 ⚠ | FLOW-02 |
| JOB-07 | DONE | 2 선택 기능 실검증 | JOB-02, INT-02 |
| JOB-08 | DONE | 2 선택 기능 실검증 | JOB-02 |
| JOB-09 | DONE | 2 선택 기능 실검증 | JOB-03 |
| JOB-10 | DONE | 2 선택 기능 실검증 | RT-02, RT-04 |
| JOB-11 | DONE | 3 특정 어댑터만 | INT-04 |
| JOB-12 | DONE | 2 선택 기능 실검증 | JOB-01, JOB-04 |
| HTTP-01 | DONE | 5 외부 앱 조합 필요 ⚠ | HTTP-01 |
| HTTP-02 | DONE | 5 외부 앱 조합 필요 ⚠ | HTTP-02 |
| HTTP-03 | DONE | 5 외부 앱 조합 필요 ⚠ | HTTP-05, FILE-01 |
| HTTP-04 | DONE | 2 선택 기능 실검증 | INT-02, RT-03 |
| HTTP-05 | DONE | 2 선택 기능 실검증 | RT-03, SDK-02 |
| HTTP-06 | DONE | 2 선택 기능 실검증 | AUTH-03, AUTH-05 |
| HTTP-07 | DONE | 5 외부 앱 조합 필요 ⚠ | HTTP-06 |
| HTTP-08 | DONE | 7 의도적 제외 ⚠ | HTTP-07 |
| HTTP-09 | DONE | 6 구현됐으나 미검증 ⚠ | INT-03 |
| HTTP-10 | DONE | 2 선택 기능 실검증 ⚠ | INT-03 |
| HTTP-11 | DONE | 2 선택 기능 실검증 | INT-02 |
| HTTP-12 | DONE | 2 선택 기능 실검증 | HTTP-04, INT-02 |
| RT-01 | DONE | 1 기본 경로 실검증 | RT-01, SDK-02 |
| RT-02 | DONE | 2 선택 기능 실검증 | RT-02 |
| RT-03 | DONE | 4 확장으로 구현 가능 ⚠ | RT-01 |
| RT-04 | DONE | 4 확장으로 구현 가능 ⚠ | RT-04 |
| RT-05 | DONE | 2 선택 기능 실검증 | FILE-01, FILE-03 |
| RT-06 | DONE | 2 선택 기능 실검증 | FILE-03, EXT-01 |
| RT-07 | DONE | 5 외부 앱 조합 필요 ⚠ | FILE-01, EXT-01, DATA-08 |
| RT-08 | BLOCKED_ENV | 3 특정 어댑터만 | FILE-02, OPS-05 |
| RT-09 | DONE | 3 특정 어댑터만 | FILE-03 |
| RT-10 | DONE | 2 선택 기능 실검증 | INT-04, EXT-01 |
| RT-11 | DONE | 6 구현됐으나 미검증 ⚠ | INT-04 |
| RT-12 | DONE | 3 특정 어댑터만 | INT-04, CACHE-02 |
| RT-13 | DONE | 3 특정 어댑터만 | ARCH-05, OPS-05 |
| RT-14 | DONE | 7 의도적 제외 ⚠ | OPS-06, ARCH-05 |
| OPS-01 | DONE | 2 선택 기능 실검증 | SDK-04 |
| OPS-02 | DONE | 1 기본 경로 실검증 | LANG-01, LANG-02, SDK-03, EXT-01 |
| OPS-03 | DONE | 2 선택 기능 실검증 | OPS-02 |
| OPS-04 | DONE | 2 선택 기능 실검증 | OPS-02, OPS-04 |
| OPS-05 | DONE | 2 선택 기능 실검증 | OPS-01, OPS-02 |
| OPS-06 | DONE | 1 기본 경로 실검증 | SDK-02 |
| OPS-07 | DONE | 2 선택 기능 실검증 | OPS-03 |
| OPS-08 | DONE | 6 구현됐으나 미검증 ⚠ | OPS-03, RC-03 |
| OPS-09 | IN_PROGRESS | 6 구현됐으나 미검증 | RC-03, JOB-04 |
| OPS-10 | IN_PROGRESS | 6 구현됐으나 미검증 | OPS-04, OPS-05 |
| OPS-11 | DONE | 1 기본 경로 실검증 | DEFAULT-01, DEFAULT-03, OPS-01 |
| OPS-12 | IN_PROGRESS | 6 구현됐으나 미검증 | DX-03, RC-04 |
| DX-01 | DONE | 1 기본 경로 실검증 | AI-01 |
| DX-02 | DONE | 1 기본 경로 실검증 | AI-01, LANG-02 |
| DX-03 | DONE | 1 기본 경로 실검증 | AI-03 |
| DX-04 | DONE | 1 기본 경로 실검증 | AI-03 |
| DX-05 | DONE | 1 기본 경로 실검증 | AI-02, OPS-01 |
| DX-06 | DONE | 6 구현됐으나 미검증 ⚠ | BENCH-04, AI-01 |
| DX-07 | DONE | 6 구현됐으나 미검증 ⚠ | AI-02, AI-04 |
| DX-08 | IN_PROGRESS | 6 구현됐으나 미검증 | DX-01, DX-04 |
| APP-01 | DONE | 1 기본 경로 실검증 ⚠ | CLEAN-02, BENCH-01, BENCH-02 |
| APP-02 | DONE | 3 특정 어댑터만 | CLEAN-02, BENCH-01, BENCH-02 |
| APP-03 | DONE | 1 기본 경로 실검증 ⚠ | BENCH-01, BENCH-02 |
| APP-04 | DONE | 1 기본 경로 실검증 | BENCH-01, FLOW-03, SEC-02 |
| APP-05 | DONE | 6 구현됐으나 미검증 ⚠ | CLEAN-02, BENCH-01, BENCH-02 |
| APP-06 | DONE | 6 구현됐으나 미검증 ⚠ | CLEAN-02, BENCH-01, BENCH-02 |
| APP-07 | DONE | 4 확장으로 구현 가능 ⚠ | RT-01, RT-04, BENCH-02 |
| APP-08 | DONE | 2 선택 기능 실검증 | EXT-01, INT-04, BENCH-02 |
| APP-09 | DONE | 6 구현됐으나 미검증 ⚠ | BENCH-03, BENCH-04 |
| APP-10 | IN_PROGRESS | 6 구현됐으나 미검증 | RC-01, RC-02, BENCH-05 |
| APP-11 | DONE | 6 구현됐으나 미검증 ⚠ | PHI-03, RC-05 |

## 기존 행에 직접 대응하지 않는 신규 항목

CLEAN-01, CLEAN-04, ARCH-02, LANG-04, DEFAULT-04, AUTH-02, FLOW-04, INT-01, INT-05, DX-02.

## 다음 수용 검토

각 신규 ID가 실제 사용하는 기존 근거에 exact SHA·실행 결과·기능 표면을 연결한다. 구현·부분 충족·정책 결정·실행 부재를 구분하고 새 요구에서 부족한 부분을 실제 수직 패키지로 처리한다. 신규 장부의 RC-01은 IN_PROGRESS이며 독립 리뷰 및 assertion 대응을 완료하기 전 DONE 금지.
