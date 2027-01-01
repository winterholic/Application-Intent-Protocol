//! Offline projection: intentionally not a secret-prepared command.
use super::*;

pub(super) fn generate(file: &Path, config_path: &Path) -> Result<Value, Value> {
    let facts = load(file, false)?.output.execution;
    // Ordinary bounded parsing and in-memory shape checks. No secret
    // provider preparation, no infrastructure construction or network I/O.
    let config = configuration_with_mode(config_path, Gate::Preflight)?;
    let adapter = adapter::resolve(&config)?;
    if adapter == Adapter::Mariadb {
        return Err(error("REST_CONFIG", "REST serving is not supported by this adapter"));
    }
    infrastructure::validate_rest_openapi(&config, adapter.is_mysql_family())?;
    spike_v6_transport::rest_openapi::generate(&config.rest_routes, &facts, config.wire.id_wire(), config.tenancy.is_some())
        .map_err(|message| error("REST_CONFIG", message))
}
