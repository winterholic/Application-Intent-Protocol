# SEC-10 secret provider(Vault 호환) 설계 결정

상태: 구현됨. 승인: 창시자 2026-12-26(새 계약 승인, 실제 클라우드 KMS 없이 로컬 Vault 호환 컨테이너 허용). 구현 증거: `plan-docs/backend-capability/sec10-secret-provider-impl-2026-12-26-claude.md`.

## 문제

비밀은 프로세스 환경 변수뿐이다. 환경 변수는 배포 도구와 `/proc`, 자식 프로세스에 노출되고 회전(rotation) 절차와 장애 동작이 정의돼 있지 않다. 수용 기준은 worker와 로그의 비밀 노출 차단, rotation, provider 장애다.

## 선택한 설계

1. 설정 파일의 `*_env` 규약을 바꾸지 않는다. 선택 항목 `secrets.map`이 "이 환경 변수 이름은 provider가 답한다"를 선언하고, 서비스의 모든 비밀 읽기(`database_url_env`, 외부 연동 secret/oauth, webhook 서명, metrics token, RAG api key, broker 비밀번호, trigger 비밀 등)는 `secrets::var`를 지난다. 이름이 map에 있으면 provider 값, 아니면 환경 변수다. 새 DSL·wire·fingerprint 변경이 없다.
2. provider는 Vault KV v2 HTTP API(OpenBao 호환)다. 로컬 시험은 `hashicorp/vault` dev 컨테이너, CI는 service container다. 실제 클라우드 KMS·계정은 쓰지 않는다. `https`만, loopback은 `http` 허용, 리다이렉트·프록시 무시, 응답 64KiB 상한, 값 1~8192바이트, 경로는 마운트를 벗어나지 못함.
3. 부트스트랩 token은 `token_env` 또는 `token_file` 하나이며 map에 넣을 수 없다(순환 방지). 어디에도 출력하지 않는다.
4. 시작 시 한 번 해석한다. 하나라도 실패하면 어느 값도 남기지 않고 stable code(`SECRET_PROVIDER_UNAVAILABLE`·`_DENIED`, `SECRET_NOT_FOUND`·`SECRET_INVALID`·`SECRET_TOKEN_MISSING`)로 중단한다. **환경 변수로 대체하지 않는다.** 장애나 삭제된 secret이 옛 credential로 조용히 운영되는 것이 더 나쁘다.
5. 값은 프로세스 메모리에만 두고 `set_var`로 환경에 쓰지 않는다. worker는 이미 `env_clear` 뒤 PATH와 운영자가 선언한 항목만 받으므로 worker가 비밀을 물려받지 않는다(시험으로 고정). 오류·보고서는 값, 경로, 필드, token을 담지 않는다.
6. rotation은 provider에 새 KV 버전을 쓰고 다시 시작하는 것이다. `aip service secrets check`가 이름별 KV 버전을 보여 준다(값 없음). 실행 중 자동 갱신은 하지 않는다: 값을 이미 복사해 쓴 연결(DB 풀, 서명 키, 연동 broker)을 일관되게 바꾸려면 객체별 재구성 계약이 필요하고, 부분 갱신은 두 값이 섞이는 순간을 만든다.
7. provider 장애는 새 프로세스의 시작만 막는다. 실행 중 프로세스는 요청 경로에서 provider를 부르지 않으므로 영향이 없다.

## 기각한 대안

- 정의 언어·설정에 `secret("path")` 새 문법: 모든 `*_env` 항목을 바꿔야 하고 기존 설정이 깨진다.
- 해석한 값을 `set_var`로 환경에 주입: 호출부는 편하지만 자식과 worker가 환경을 통해 물려받을 위험이 있고(Rust 2024에서 `set_var`는 unsafe), 환경 노출이라는 원래 문제가 남는다.
- provider 장애 시 환경 변수로 대체: 위 4번.
- 주기 갱신: 위 6번.

## 호환성

`secrets`가 없으면 동작이 이전과 같다(`secrets::var`는 `std::env::var`로 그대로 간다). 새 명령 `aip service secrets check`, 새 설정 키 `secrets`, 새 오류 코드 5개는 모두 추가다.

## 한계

- 부트스트랩 token은 여전히 환경 변수나 파일이며 그 보호는 배포 환경의 몫이다.
- 실행 중 갱신 없음. 동적 secret lease와 AppRole·Kubernetes 인증은 범위 밖이다(token을 외부에서 발급해 넘긴다).
- 실제 클라우드 KMS는 시험하지 않았다. 프로토콜 호환(Vault, OpenBao)만 주장한다. 시험은 Vault dev 서버(HashiCorp 1.18)에서 실행했다.
