//! `aip service objects probe` (RT-08): runs the provider probe against the configured S3 or GCS bucket, so the first thing a
//! deployment learns about its CORS, IAM, expiry or multipart set-up is a report, not a failed customer upload.
use crate::diagnostics::error;
use crate::infrastructure::{ObjectsConfig, build_objects};
use crate::{Config, ObjectsCommand};
use aip_execution::objects::{S3Config, S3Store};
use aip_execution::provider_probe::{self, Options};
use serde_json::{Value, json};
use spike_v6_transport::infrastructure::ObjectStorage;

pub(crate) async fn run(config: Config, command: ObjectsCommand) -> Result<Value, Value> {
    run_with_environment(config, command, &|name| crate::secrets::var(name).ok()).await
}

async fn run_with_environment(config: Config, command: ObjectsCommand, lookup: &impl Fn(&str) -> Option<String>) -> Result<Value, Value> {
    let ObjectsCommand::Probe { origin, denied_origin, unprivileged_access_key_env, unprivileged_secret_key_env, no_expiry_check } = command;
    let storage = build_objects(&config, lookup)?.ok_or_else(|| error("OBJECTS_UNAVAILABLE", "objects 설정이 없음"))?;
    let base = match &storage {
        ObjectStorage::S3(store) => (**store).clone(),
        ObjectStorage::GcsHmac(store) => store.s3_compatible_store().clone(),
        ObjectStorage::Local(_) => {
            return Err(error("OBJECTS_UNAVAILABLE", "local object store는 provider probe 대상이 아님(S3 또는 gcs_hmac만 해당)"));
        }
    };
    let unprivileged = match (&unprivileged_access_key_env, &unprivileged_secret_key_env) {
        (None, None) => None,
        (Some(access), Some(secret)) => Some(unprivileged_store(&config, access, secret, lookup)?),
        _ => return Err(error("BAD_ARGUMENT", "--unprivileged-access-key-env와 --unprivileged-secret-key-env는 함께 지정해야 함")),
    };
    let options = Options { allowed_origins: origin, denied_origin, unprivileged, check_expiry: !no_expiry_check };
    let report = provider_probe::run(&base, &options).await;
    let ok = report.ok();
    let mut value = report.to_json();
    value["provider"] = json!(match storage {
        ObjectStorage::S3(_) => "s3",
        _ => "gcs_hmac",
    });
    if ok { Ok(value) } else { Err(value) }
}

/// The same bucket, endpoint and trust as the configuration, with different credentials.
fn unprivileged_store(config: &Config, access_env: &str, secret_env: &str, lookup: &impl Fn(&str) -> Option<String>) -> Result<S3Store, Value> {
    let read = |name: &str| {
        if !crate::valid_env_name(name) {
            return Err(error("BAD_ARGUMENT", "환경 변수 이름 형식 오류"));
        }
        lookup(name).filter(|value| !value.is_empty()).ok_or_else(|| error("BAD_ARGUMENT", "지정한 환경 변수가 비어 있음"))
    };
    let (access, secret) = (read(access_env)?, read(secret_env)?);
    match &config.objects {
        Some(ObjectsConfig::S3 { endpoint, bucket, region, ca_file, .. }) => {
            let mut s3 = S3Config::new(endpoint, bucket, region, access, secret);
            if let Some(path) = ca_file {
                s3 = s3.with_root_certificate_pem(&std::fs::read(path).map_err(|_| error("BAD_ARGUMENT", "ca_file을 읽을 수 없음"))?);
            }
            S3Store::new(s3).map_err(|_| error("BAD_ARGUMENT", "unprivileged 자격 증명으로 store를 만들 수 없음"))
        }
        Some(ObjectsConfig::GcsHmac { bucket, .. }) => {
            let store = aip_execution::gcs::GcsStore::new(aip_execution::gcs::GcsConfig::new(bucket, access, secret))
                .map_err(|_| error("BAD_ARGUMENT", "unprivileged 자격 증명으로 store를 만들 수 없음"))?;
            Ok(store.s3_compatible_store().clone())
        }
        _ => Err(error("OBJECTS_UNAVAILABLE", "S3 또는 gcs_hmac 설정이 필요함")),
    }
}
