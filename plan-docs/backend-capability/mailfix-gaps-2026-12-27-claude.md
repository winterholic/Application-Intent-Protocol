# mailfix 잔여 3건 증거 (2026-12-27)

> Repository purification note: historical application-specific references were retired. Retained assertions describe historical design or evidence at the old revision, not current independent acceptance.

범위: Linux CI 회귀 1건, EXEC-08 잔여, EXEC-01 잔여. 공용 ledger는 고치지 않았다. 이 문서는 실행한 증거만 적고 수용 판정은 하지 않는다.

## 1. Linux CI 회귀: historical application evidence (retired; not current proof) 메일 connect-stage 복구 (met)

- 증상: `worker-jobs-linux.yml` run 51992337593(SHA 37a44af9), 단계 "Verify isolated historical application evidence (retired; not current proof) mail delivery and connect-stage recovery", [historical source retired]이 `fetch failed ... ECONNREFUSED`로 실패.
- 원인(제품 회귀, 테스트 가정 아님): f17e8721이 PostgreSQL job settle 경로에 `eprintln!("job_attempt_finished ...")`를 넣었다. historical application evidence (retired; not current proof) harness([historical source retired])는 서버 기동 뒤 `server.stdout.destroy(); server.stderr.destroy()`로 파이프를 닫는다. 첫 job attempt가 settle될 때 `eprintln!`이 닫힌 파이프에서 panic해 서버 프로세스가 exit 1로 죽었고 SDK는 서버 포트에 ECONNREFUSED를 받았다. 로컬에서 이전 바이너리는 job 완료 약 2.2초 뒤 서버가 `SRVEXIT 1`(other side closed)로 죽고 수정 바이너리는 살아 있음을 재현했다.
- 수정(7501ae84): `spike_v6_transport::log_line!`(닫힌 stderr에서 panic하지 않는 `let _ = writeln!`)을 만들고 런타임의 모든 `eprintln!`을 바꿨다(spike-v6-transport, aip-service의 mysql_jobs·brokers). 테스트는 약화하지 않았다.
- 회귀 테스트: `spikes/spike-v6-transport/tests/log_line_closed_stderr.rs::log_line_survives_a_closed_stderr_pipe`(자식 프로세스를 stderr 읽기 끝을 닫은 채 실행). 매크로를 `eprintln!`으로 되돌린 대조 실행은 FAILED였다. CI 단계 "Run durable worker, retry, schedule, webhook and outbox jobs"에 `--test log_line_closed_stderr`를 추가했다.
- CI: run 51995663493(SHA 7501ae84) 전체 success이고 mail 단계 success. 이후 SHA 3ba22bab의 run 51999092042와 c963440f의 51999349548에서도 mail 단계 success, 최종 5458c5a5의 run 52002290774 전체 success.

## 2. EXEC-08 잔여: job status의 업무 거절 사유 (met)

- 결정: [EXEC-08-job-rejection-status-2026-12-27-claude.md](../decisions/EXEC-08-job-rejection-status-2026-12-27-claude.md). 구현 증거: [exec08-job-rejection-status-impl-2026-12-27-claude.md](exec08-job-rejection-status-impl-2026-12-27-claude.md). 커밋 3ba22bab.
- 기준과 상태:
  1. PostgreSQL `aip_jobs` 열과 MySQL 동등 열, 기존 schema의 마이그레이션(PG `aip service migrate`, MySQL 재채택): met. 테스트 `aip-migrate --lib historical_kinds_name_the_exact_missing_job_columns`, `pre_reject_job_schema_upgrade_adds_only_the_reject_columns`, 무시된 `explicit_parent_job_schema_upgrade_adds_trace_id_and_rejects_drift`, MySQL `mysql_job_store_exposes_a_business_rejection_and_upgrades_older_job_tables`.
  2. `/jobs/status`의 `run.rejection {appCode, message}`, 한도 검사, 스택·경로 비노출, 보관 기간 밖과 만료·redrive에서 제거: met. `aip-execution --test jobs::a_business_rejection_is_readable_by_its_owner_only_and_only_for_its_run`, `exec08_error_classes`(Node·Python worker, PG), `mysql_exec_contracts::extension_access_and_error_classes_hold_on_mysql`(Node·Python, MySQL), `job_retry`(잘못된 거절은 사유 없음, `/jobs/result`는 사유 없음).
  3. TypeScript와 Python SDK의 타입 필드와 재검증: met. `jobs.test.ts`("status exposes the business reason of a rejected job and refuses a reason it cannot trust"), `python_sdk_test::test_job_status_exposes_a_business_rejection_and_refuses_one_it_cannot_trust`, OPS-06 parity 시나리오 `jobs-rejection`, 생성 Python `JobRejection` TypedDict(`spikes/spike-v5-sdk/src/python.rs`).
- 로컬 명령: `cargo test --manifest-path spikes/spike-v6-transport/Cargo.toml --test exec08_error_classes`(1 passed), `cargo test -p aip-cli --features mysql --test mysql_exec_contracts -- --ignored --test-threads=1`(1 passed), `cargo test -p aip-migrate --features mysql --test mysql_jobs -- --ignored --test-threads=1`(14 passed), `node --test spikes/spike-v6-transport/client/jobs.test.ts product/tests/sdk-parity-matrix.test.mjs product/tests/sdk-parity-wire.test.mjs`(99 pass), Python 170 passed.
- CI: Extension execution resources 51999094775 success(exec08_error_classes), Database contracts 51999097453 success(PG·MySQL·MariaDB의 mysql_jobs 포함), Focused recovery evidence 51999103343 success(Python SDK), Operations gaps 51999100402의 `sdk-parity`와 `service-postgres-17` success, Linux worker jobs 52002290774 success(`job_retry`, `jobs.test.ts`, `aip-execution --test jobs`, MySQL `mysql_exec_contracts`와 `mysql_jobs`).
- 남은 한계: Operations gaps 51999100402의 macOS 두 플랫폼 job은 이 문서 작성 시점에 `macos-15`가 cancelled, `macos-15-intel`이 진행 중이었고 실패한 단계는 없다(이 변경과 무관한 플랫폼 matrix). 중첩 job 자식의 거절 사유는 부모 journal에 남지 않는다(기존 계약).

## 3. EXEC-01 잔여: MySQL ABI 거절 테스트 (met)

- 테스트: `crates/aip-cli/tests/mysql_extension_abi.rs::the_abi_declaration_gates_write_and_job_extensions_identically_in_both_languages_on_mysql`(커밋 c963440f). PostgreSQL `extension_abi`의 MySQL 쌍이다. 선언이 없는 모듈과 ABI 1은 `ctx.abi == 1`로 실행되고, ABI 2와 잘못된 값은 쓰기 확장과 durable job 모두 `WIRE.EXTENSION_ABI_UNSUPPORTED`로 실행 전에 거절된다(retry never, 쓰기 없음, 1회 시도, 모듈 이름·선언 값·`appCode`·`rejection` 비노출). Node와 Python의 결과가 같다.
- 제외: 동기 읽기 operation은 MySQL 어댑터에 경로가 없고 `WIRE.ADAPTER_UNSUPPORTED`다(`mysql_exec_contracts`가 확인). 따라서 읽기 쌍은 없다.
- 대조 실행: `("future", Some("2"), false)`를 `true`로 바꾸면 실제 거절 응답(`WIRE.EXTENSION_ABI_UNSUPPORTED`)과 충돌해 FAILED(`left: Null, right: {"abi":1,"name":"future"}`). 원복했다.
- 로컬: `cargo test -p aip-cli --features mysql --test mysql_extension_abi -- --ignored --test-threads=1` -> `1 passed` (MySQL 8.4, 11.70s).
- CI: `worker-jobs-linux.yml`의 새 단계 "Verify MySQL refuses a module that needs a newer extension ABI before it runs (EXEC-01), identically in Node and Python"가 run 51999349548과 52002290774에서 success.

## 부수 발견: RT-06 convert module의 Linux 바이트 동일성 실패 (고침)

- 증상: run 51999092042와 51999349548(SHA 3ba22bab, c963440f)의 단계 "RT-06 convert module ..."에서 `product/modules/tests/convert.test.mjs`의 팔레트 썸네일이 Node 72바이트, Python 70바이트로 불일치. macOS에서는 통과.
- 원인: 2d3d326a(RT-06)가 같은 입력을 Node 내장 zlib과 CPython의 시스템 zlib 두 구현으로 압축해 같은 바이트를 기대했다. 두 구현은 레벨 9에서도 같은 압축 결과를 보장하지 않는다. 내 변경과 무관하다(내 item 1 green run 7501ae84 이후에 들어온 커밋).
- 수정(5458c5a5): 두 모듈이 stored deflate 블록(압축 없음)과 adler32로 zlib 스트림을 쓴다. 테스트는 그대로다. 0, 1, 65535, 65536, 200001 바이트 입력을 두 언어로 `zlib`로 되풀어 검증했다. CI: run 52002290774 success.
