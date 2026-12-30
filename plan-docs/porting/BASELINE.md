# 이전 원본 앱 API 기준선 (역사 기록)

원본 앱에 종속된 재생 코드, 실행 환경 파일과 결과 JSON은 프레임워크 독립 정제 과정에서 현재 트리에서 제거했다. 전체 기존 증거와 당시 범위는 Git 커밋 583d1bdfecb405ff4421c81d178bae87608861d7에서 복구할 수 있다. 원본의 과거 결과를 현재 제품 검증으로 계산하지 않는다.

## 독립 검증 방법

- 재현 환경은 소유한 격리 fixture에 한정한다. 기존 자원을 발견하면 시작하지 않는다. 준비 실패와 실행 예외에서도 정리하고, 실행과 정리 실패는 모두 기록한다.
- 입력 archive는 안전한 정규 파일만 staging한 뒤 새 빈 경로에 게시한다. 경로 이탈, 링크, 중복, 용량 초과, 기존 파일 덮어쓰기를 거부한다.
- 계약·의미·영속 상태는 tools/verification_receipts.py의 독립 expected plan에 비교하며, tools/test_verification_receipts.py에서 synthetic 결과와 소유한 파일만 사용해 검사한다. 누락, 중복, 실패, 부분 실행, 범위 과장, 민감값 또는 출처/해시 불일치는 성공으로 처리하지 않는다.
- 현재 범용 실행·정리 헬퍼는 tools/replay_safety.py이고 기존 broad Verify 도구 단위검사에서 tools/test_replay_safety.py를 발견한다. 실제 제품 SDK/DB/브라우저와 native gate는 별개다.
