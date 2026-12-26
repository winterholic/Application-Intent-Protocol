//! Service configuration of the managed-file quarantine (RT-05): which buckets are scanned, and by what.
//!
//! ```json
//! "file_scan": {"buckets": ["uploads"],
//!   "scanner": {"kind": "clamd", "address": "clamav.internal:3310", "timeout_ms": 20000, "allow_private_networks": true}}
//! ```
use super::error;
use aip_execution::file_scan::{ClamdScanner, Quarantine, ScanSettings};
use serde::Deserialize;
use serde_json::Value;
use std::{collections::HashSet, sync::Arc, time::Duration};

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileScanConfig {
    /// Declared `files` buckets whose new files start in quarantine. Existing files, and every other bucket, are unchanged.
    pub buckets: Vec<String>,
    pub scanner: ScannerConfig,
    /// Seconds between passes of the scan worker when nothing is due (default 1).
    #[serde(default)]
    pub poll_ms: Option<u64>,
    /// Files one pass claims (default 8).
    #[serde(default)]
    pub batch: Option<usize>,
    /// Seconds a claimed file stays reserved for one worker before another may take it (default 120).
    #[serde(default)]
    pub lease_seconds: Option<u64>,
    /// A file still unscanned after this long is rejected with reason `timeout` instead of waiting forever (default 86400).
    #[serde(default)]
    pub max_pending_seconds: Option<u64>,
}

#[derive(Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum ScannerConfig {
    /// A ClamAV `clamd` reached over TCP (`INSTREAM`). The host name is resolved again on every scan.
    Clamd {
        /// `host:port`, `[v6]:port`
        address: String,
        #[serde(default = "default_timeout_ms")]
        timeout_ms: u64,
        #[serde(default)]
        allow_loopback: bool,
        /// A scanner on a private network (the usual place for one) must be named explicitly.
        #[serde(default)]
        allow_private_networks: bool,
    },
}

fn default_timeout_ms() -> u64 {
    20_000
}

pub(crate) fn build(config: Option<&FileScanConfig>) -> Result<Option<Quarantine>, Value> {
    let Some(config) = config else { return Ok(None) };
    let invalid = |message: &str| error("FILE_SCAN_CONFIG", &format!("file_scan 설정 오류: {message}"));
    let buckets: HashSet<String> = config.buckets.iter().cloned().collect();
    if config.buckets.is_empty() || buckets.len() != config.buckets.len() || config.buckets.len() > 64 {
        return Err(invalid("buckets는 중복 없는 1~64개여야 함"));
    }
    if config.buckets.iter().any(|bucket| {
        bucket.is_empty() || bucket.len() > 128 || !bucket.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    }) {
        return Err(invalid("bucket 이름이 올바르지 않음"));
    }
    let defaults = ScanSettings::default();
    let settings = ScanSettings {
        poll: config.poll_ms.map_or(defaults.poll, Duration::from_millis),
        batch: config.batch.unwrap_or(defaults.batch),
        lease: config.lease_seconds.map_or(defaults.lease, Duration::from_secs),
        max_pending: config.max_pending_seconds.map_or(defaults.max_pending, Duration::from_secs),
    };
    if let Some(problem) = settings.problem() {
        return Err(invalid(problem));
    }
    let ScannerConfig::Clamd { address, timeout_ms, allow_loopback, allow_private_networks } = &config.scanner;
    let (host, port) = address.rsplit_once(':').ok_or_else(|| invalid("scanner.address는 host:port여야 함"))?;
    let port: u16 = port.parse().map_err(|_| invalid("scanner.address의 port가 올바르지 않음"))?;
    let scanner = ClamdScanner::new(host, port, Duration::from_millis(*timeout_ms), *allow_loopback, *allow_private_networks)
        .map_err(invalid)?;
    Ok(Some(Quarantine { buckets, scanner: Arc::new(scanner), settings, store: None }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn parse(value: Value) -> Result<FileScanConfig, serde_json::Error> {
        serde_json::from_value(value)
    }

    #[test]
    fn a_valid_section_builds_and_every_malformed_one_is_refused() {
        let good = json!({"buckets":["uploads"],"scanner":{"kind":"clamd","address":"clamav.internal:3310","allow_private_networks":true}});
        let built = build(Some(&parse(good.clone()).unwrap())).unwrap().unwrap();
        assert!(built.buckets.contains("uploads") && built.store.is_none());
        assert_eq!(built.settings.batch, 8);
        assert!(build(None).unwrap().is_none());
        assert!(
            build(Some(&parse(json!({"buckets":["a"],"scanner":{"kind":"clamd","address":"[::1]:3310","allow_loopback":true}})).unwrap())).is_ok()
        );
        for bad in [
            json!({"buckets":[],"scanner":{"kind":"clamd","address":"h:1"}}),
            json!({"buckets":["a","a"],"scanner":{"kind":"clamd","address":"h:1"}}),
            json!({"buckets":["a b"],"scanner":{"kind":"clamd","address":"h:1"}}),
            json!({"buckets":["a"],"scanner":{"kind":"clamd","address":"nohost"}}),
            json!({"buckets":["a"],"scanner":{"kind":"clamd","address":"h:notaport"}}),
            json!({"buckets":["a"],"scanner":{"kind":"clamd","address":"h:0"}}),
            json!({"buckets":["a"],"scanner":{"kind":"clamd","address":"h:1","timeout_ms":1}}),
            json!({"buckets":["a"],"scanner":{"kind":"clamd","address":"h:1"},"batch":0}),
            json!({"buckets":["a"],"scanner":{"kind":"clamd","address":"h:1"},"poll_ms":1}),
            json!({"buckets":["a"],"scanner":{"kind":"clamd","address":"h:1"},"max_pending_seconds":5}),
        ] {
            assert!(build(Some(&parse(bad.clone()).unwrap())).is_err(), "{bad}");
        }
        for unknown in [
            json!({"buckets":["a"],"scanner":{"kind":"clamd","address":"h:1"},"extra":1}),
            json!({"buckets":["a"],"scanner":{"kind":"virustotal","address":"h:1"}}),
            json!({"buckets":["a"],"scanner":{"kind":"clamd","address":"h:1","api_key":"x"}}),
        ] {
            assert!(parse(unknown.clone()).is_err(), "{unknown}");
        }
    }
}
