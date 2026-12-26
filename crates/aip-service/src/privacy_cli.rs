//! `aip service privacy`: operator administration of SEC-13 / SEC-14 state. Runs with the migration role.
use crate::diagnostics::error;
use crate::{Config, PrivacyCommand, migrate_database_url};
use serde_json::{Value, json};
use spike_v6_transport::privacy;
use std::time::Duration;

pub(crate) async fn run(config: Config, command: PrivacyCommand) -> Result<Value, Value> {
    let infra = aip_execution::infrastructure_schema(&config.schema).map_err(|_| error("PRIVACY_FAILED", "schema 이름 오류"))?;
    let mut db = tokio::time::timeout(Duration::from_secs(5), spike_v2_read::connect_owned_with_url(&migrate_database_url(&config)?))
        .await
        .map_err(|_| error("DB_CONNECT", "DB 연결 기한 초과"))?
        .map_err(|_| error("DB_CONNECT", "DB 연결 실패"))?;
    let failed = |e: String| error("PRIVACY_FAILED", &e);
    if let PrivacyCommand::Enable = command {
        let audit: bool = db
            .query_one("SELECT to_regclass($1) IS NOT NULL", &[&format!("{infra}.aip_audit")])
            .await
            .map_err(|_| error("PRIVACY_FAILED", "감사 테이블 확인 실패"))?
            .get(0);
        if !audit {
            return Err(error("PRIVACY_UNAVAILABLE", "감사 테이블이 없음: aip service provision 또는 서버 시작이 먼저 필요함"));
        }
        // Refreshes the audit trigger too (idempotent), so a table made by an earlier build accepts the redaction the erase functions do.
        db.batch_execute(&spike_v3_write::audit_ddl(&infra))
            .await
            .map_err(|_| error("PRIVACY_FAILED", "audit trigger 갱신 실패(migration 역할 확인)"))?;
        db.batch_execute(&privacy::privacy_ddl(&infra))
            .await
            .map_err(|_| error("PRIVACY_FAILED", "privacy 테이블 생성 실패(migration 역할의 CREATE 권한 확인)"))?;
        return Ok(json!({"ok":true,"infrastructureSchema":infra}));
    }
    let present: bool = db
        .query_one("SELECT to_regclass($1) IS NOT NULL", &[&format!("{infra}.aip_erase_targets")])
        .await
        .map_err(|_| error("PRIVACY_FAILED", "privacy 테이블 확인 실패"))?
        .get(0);
    if !present {
        return Err(error("PRIVACY_UNAVAILABLE", "privacy가 켜지지 않음: aip service privacy enable을 먼저 실행"));
    }
    match command {
        PrivacyCommand::Enable => unreachable!("handled above"),
        PrivacyCommand::AccountState { actor, state, reason } => {
            privacy::set_account_state(&mut db, &config.schema, &infra, actor, &state, &reason).await.map_err(|e| error("BAD_ACCOUNT_STATE", &e))
        }
        PrivacyCommand::Deliveries { limit } => {
            Ok(json!({"ok":true,"deliveries":privacy::list_deliveries(&db, &infra, limit).await.map_err(failed)?}))
        }
        PrivacyCommand::ResolveDelivery { id, abandon } => {
            let changed = privacy::resolve_delivery(&db, &infra, id, !abandon).await.map_err(failed)?;
            Ok(json!({"ok":true,"id":id,"changed":changed}))
        }
        PrivacyCommand::RequireConsent { resource, operation, purpose, version, remove } => {
            let bad = |m: &str| error("BAD_CONSENT_REQUIREMENT", m);
            if !remove {
                let consent =
                    config.privacy.as_ref().and_then(|p| p.consent.as_ref()).ok_or_else(|| bad("service.json에 privacy.consent 설정이 없음"))?;
                let declared = consent.purposes.get(&purpose).ok_or_else(|| bad("privacy.consent.purposes에 없는 purpose"))?;
                if version.as_ref().is_some_and(|v| !declared.versions.contains(v)) {
                    return Err(bad("purpose에 선언되지 않은 version"));
                }
                let facts: Value = db
                    .query_one(&format!("SELECT facts FROM {}.aip_migrate_meta WHERE singleton", config.schema), &[])
                    .await
                    .map_err(|_| error("PRIVACY_FAILED", "배포 facts 읽기 실패"))?
                    .get(0);
                let resource_facts = &facts["resources"][resource.as_str()];
                let known = if operation == spike_v3_write::delegation::CREATE_OPERATION {
                    !resource_facts["exposeCreate"].is_null()
                } else {
                    !resource_facts["transitions"][operation.as_str()].is_null()
                };
                if !known {
                    return Err(bad("배포된 정의에 없는 resource 또는 operation"));
                }
            }
            let tables = spike_v3_write::consent_gate::ConsentTables {
                required: format!("{infra}.aip_consent_required"),
                events: format!("{infra}.aip_consent_events"),
            };
            let changed = spike_v3_write::consent_gate::require(&db, &tables, &resource, &operation, &purpose, version.as_deref(), remove)
                .await
                .map_err(|e| bad(&e))?;
            Ok(json!({"ok":true,"resource":resource,"operation":operation,"purpose":purpose,"version":version,"required":!remove,"changed":changed}))
        }
        PrivacyCommand::EraseStatus { request } => {
            privacy::erase_status(&*db, &infra, request).await.map(|r| json!({"ok":true,"request":r})).map_err(|c| error("ERASE_STATUS_FAILED", c))
        }
        PrivacyCommand::EraseRetry { request } => {
            let privacy_config = config.privacy.as_ref().ok_or_else(|| error("PRIVACY_UNAVAILABLE", "service.json에 privacy 설정이 없음"))?;
            spike_v2_read::sqlgen::try_set_schema(&config.schema).map_err(|_| error("PRIVACY_FAILED", "schema 이름 오류"))?;
            let facts: Value = db
                .query_one(&format!("SELECT facts FROM {}.aip_migrate_meta WHERE singleton", config.schema), &[])
                .await
                .map_err(|_| error("PRIVACY_FAILED", "배포 facts 읽기 실패"))?
                .get(0);
            // The same store the server uses, so an erase retried by the operator reaches the external objects too.
            let objects = crate::infrastructure::build_objects(&config, &|name| crate::secrets::var(name).ok())?;
            // SEC-02: under tenancy the retry also visits every tenant the account belongs to. The operator has no session, so the account
            // is named the way the membership table spells a numeric actor; an account whose actors are UUID resources cannot be entered
            // this way, and its tenant targets stay FAILED (`WIRE.ERASE_TENANT_UNREACHABLE`) until the member retries through the server.
            let tenant_model = if config.tenancy.is_some() { Some(crate::tenancy_cli::model(&config, &facts)?) } else { None };
            let actor_ref: String = db
                .query_opt(&format!("SELECT actor_id::text FROM {infra}.aip_erase_requests WHERE id=$1"), &[&request])
                .await
                .map_err(|_| error("PRIVACY_FAILED", "erase 요청 조회 실패"))?
                .map(|row| row.get(0))
                .unwrap_or_default();
            let ctx = privacy::EraseContext {
                schema: &config.schema,
                infra: &infra,
                facts: &facts,
                config: privacy_config,
                objects: objects.as_ref(),
                tenancy: tenant_model.as_ref(),
                actor_ref: &actor_ref,
            };
            let status = privacy::run_erase(&mut db, &ctx, request).await.map_err(|c| error("ERASE_STATUS_FAILED", c))?;
            Ok(json!({"ok": true, "complete": status["state"] == "DONE", "request": status}))
        }
        PrivacyCommand::Purge => {
            privacy::purge(&db, &infra).await.map_err(|c| error("PRIVACY_FAILED", c))?;
            Ok(json!({"ok":true}))
        }
    }
}
