# SEC-10 비밀 관리 구현 증거

설계: `plan-docs/decisions/SEC-10-secret-provider-2026-12-26-claude.md`. 커밋: 628242ab.

## 구현
`crates/aip-execution/src/secret_provider.rs`(Vault KV v2/OpenBao 클라이언트), `crates/aip-service/src/secrets.rs`(map 해석, `secrets::var`, `aip service secrets check`). 서비스의 모든 비밀 환경 변수 읽기가 `secrets::var`를 지난다.

## 시험
- 실제 Vault dev 서버(hashicorp/vault 1.18 컨테이너): `crates/aip-service/tests/secrets_vault.rs` 3개(`--ignored --test-threads=1`, `AIP_TEST_VAULT_ADDR/TOKEN`): rotation(새 KV 버전 + 재시작), 장애·복구(프록시 중단, 응답 없는 provider, 환경 변수 대체 없음, DB 미접속), denied/missing/invalid 코드와 출력에 값·경로·token 없음. 로컬 결과 3 passed.
- worker 노출: `tenancy_http.rs::a_worker_sees_only_the_environment_the_operator_declared` (worker가 DSN·canary 비밀을 보지 못하고 운영자가 선언한 항목과 PATH만 받음).
- 단위: `secret_provider`(2), `secrets`(3).
- CI: `worker-jobs-linux.yml`에 Vault service container와 "SEC-10" 단계.

## 한계
시작 시 한 번만 해석(실행 중 갱신 없음), 부트스트랩 token은 환경 변수 또는 파일, 클라우드 KMS 없음.
