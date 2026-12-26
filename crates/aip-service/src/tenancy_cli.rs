//! `aip service tenancy`: operator installation of the SEC-02 tenant fence. Runs with the migration role.
use crate::diagnostics::error;
use crate::{Config, TenancyCommand, migrate_database_url};
use serde_json::{Value, json};
use std::time::Duration;

pub(crate) fn model(config: &Config, facts: &Value) -> Result<spike_v6_transport::tenancy::Model, Value> {
    let declared = config.tenancy.as_ref().ok_or_else(|| error("TENANCY_UNAVAILABLE", "service.json에 tenancy 설정이 없음"))?;
    declared.validate(facts).map_err(|message| error("BAD_TENANCY", &format!("tenancy 설정 오류: {message}")))
}

pub(crate) async fn run(config: Config, command: TenancyCommand) -> Result<Value, Value> {
    let infra = aip_execution::infrastructure_schema(&config.schema).map_err(|_| error("TENANCY_FAILED", "schema 이름 오류"))?;
    let mut db = tokio::time::timeout(Duration::from_secs(5), spike_v2_read::connect_owned_with_url(&migrate_database_url(&config)?))
        .await
        .map_err(|_| error("DB_CONNECT", "DB 연결 기한 초과"))?
        .map_err(|_| error("DB_CONNECT", "DB 연결 실패"))?;
    let facts: Value = db
        .query_one(&format!("SELECT facts FROM {}.aip_migrate_meta WHERE singleton", config.schema), &[])
        .await
        .map_err(|_| error("TENANCY_FAILED", "배포 facts 읽기 실패(init 먼저)"))?
        .get(0);
    let model = model(&config, &facts)?;
    match command {
        TenancyCommand::Enable => {
            let digest = model.enable(&mut db, &config.schema, &infra).await.map_err(|m| error("TENANCY_FAILED", &m))?;
            Ok(json!({"ok":true,"digest":digest,"scoped":model.scoped_resources().collect::<Vec<_>>(),"root":model.config.root}))
        }
        TenancyCommand::Disable => {
            model.disable(&mut db, &config.schema).await.map_err(|m| error("TENANCY_FAILED", &m))?;
            Ok(json!({"ok":true,"disabled":true}))
        }
        TenancyCommand::Status => {
            // Reports what a server running as this connection's role would decide.
            let verdict = model.verify(&db, &config.schema).await;
            Ok(json!({"ok":true,"installed":verdict.is_ok(),"detail":verdict.err()}))
        }
    }
}
