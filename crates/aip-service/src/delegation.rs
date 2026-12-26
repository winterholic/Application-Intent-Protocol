//! `aip service delegation`: operator administration of SEC-07 delegated access grants. Runs with the migration role
//! (the role that owns the infrastructure tables), so the runtime role of a deployed server cannot create grants.
use crate::diagnostics::error;
use crate::{Config, Delegation, migrate_database_url};
use serde_json::{Value, json};
use spike_v3_write::delegation as grants;
use std::time::Duration;

pub(crate) async fn run(config: Config, command: Delegation) -> Result<Value, Value> {
    let infra = aip_execution::infrastructure_schema(&config.schema).map_err(|_| error("DELEGATION_FAILED", "schema 이름 오류"))?;
    let db = tokio::time::timeout(Duration::from_secs(5), spike_v2_read::connect_owned_with_url(&migrate_database_url(&config)?))
        .await
        .map_err(|_| error("DB_CONNECT", "DB 연결 기한 초과"))?
        .map_err(|_| error("DB_CONNECT", "DB 연결 실패"))?;
    let tables = grants::DelegationTables {
        grants: format!("{infra}.aip_delegations"),
        required: format!("{infra}.aip_delegation_required"),
        owner: Some(format!("{infra}.aip_delegation_owner")),
    };
    if let Delegation::Enable = command {
        let audit_present: bool = db
            .query_one("SELECT to_regclass($1) IS NOT NULL", &[&format!("{infra}.aip_audit")])
            .await
            .map_err(|_| error("DELEGATION_FAILED", "감사 테이블 확인 실패"))?
            .get(0);
        if !audit_present {
            return Err(error("DELEGATION_UNAVAILABLE", "감사 테이블이 없음: aip service provision 또는 서버 시작이 먼저 필요함"));
        }
        db.batch_execute(&grants::audit_migration_ddl(&infra))
            .await
            .map_err(|_| error("DELEGATION_FAILED", "감사 컬럼 추가 실패(migration 역할 권한 확인)"))?;
        db.batch_execute(&grants::delegation_ddl(&infra))
            .await
            .map_err(|_| error("DELEGATION_FAILED", "위임 테이블 생성 실패(migration 역할의 CREATE 권한 확인)"))?;
        return Ok(json!({"ok":true,"infrastructureSchema":infra,"note":"서버를 다시 시작해야 위임이 켜짐"}));
    }
    let present: bool = db
        .query_one("SELECT to_regclass($1) IS NOT NULL", &[&tables.grants])
        .await
        .map_err(|_| error("DELEGATION_FAILED", "위임 테이블 확인 실패"))?
        .get(0);
    if !present {
        return Err(error("DELEGATION_UNAVAILABLE", "위임이 켜지지 않음: aip service delegation enable을 먼저 실행"));
    }
    let failed = |e: String| error("DELEGATION_FAILED", &e);
    match command {
        Delegation::Enable => unreachable!("handled above"),
        Delegation::Grant(g) => {
            let id = grants::create_grant(
                &db,
                &tables,
                &grants::NewGrant {
                    grantee_actor: g.grantee,
                    subject: &g.subject,
                    audience: &g.audience,
                    resource: &g.resource,
                    operation: &g.operation,
                    valid_for_secs: g.valid_for_secs,
                    not_before_in_secs: g.not_before_in_secs,
                    created_by: &g.created_by,
                },
            )
            .await
            .map_err(|e| error("BAD_DELEGATION", &e))?;
            Ok(json!({"ok":true,"id":id}))
        }
        Delegation::Revoke { id } => {
            let revoked = grants::revoke_grant(&db, &tables, id).await.map_err(failed)?;
            Ok(json!({"ok":true,"id":id,"revoked":revoked}))
        }
        Delegation::Require { resource, operation, remove } => {
            grants::require_operation(&db, &tables, &resource, &operation, !remove).await.map_err(|e| error("BAD_DELEGATION", &e))?;
            Ok(json!({"ok":true,"resource":resource,"operation":operation,"required":!remove}))
        }
        Delegation::Owner { resource, operation, field, remove } => {
            spike_v2_read::sqlgen::try_set_schema(&config.schema).map_err(|_| error("DELEGATION_FAILED", "schema 이름 오류"))?;
            let facts: Value = db
                .query_one(&format!("SELECT facts FROM {}.aip_migrate_meta WHERE singleton", config.schema), &[])
                .await
                .map_err(|_| error("DELEGATION_FAILED", "배포 facts 읽기 실패"))?
                .get(0);
            grants::bind_owner(&db, &tables, &facts, &resource, &operation, &field, remove).await.map_err(|e| error("BAD_DELEGATION", &e))?;
            Ok(json!({"ok":true,"resource":resource,"operation":operation,"ownerField":if remove { Value::Null } else { json!(field) }}))
        }
        Delegation::List { limit } => Ok(json!({"ok":true,"grants":grants::list_grants(&db, &tables, limit).await.map_err(failed)?})),
    }
}
