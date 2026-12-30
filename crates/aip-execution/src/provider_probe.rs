//! RT-08: an operator probe that exercises an S3-compatible or GCS XML provider the way the server and a browser use it.
//!
//! The server never sees presigned transfers, so a mis-set bucket (CORS without `ETag`, a credential without multipart
//! rights, a lifecycle rule that keeps unfinished uploads) only shows up in production. `run` performs every provider-facing
//! step once under a random throwaway owner prefix, reports pass/fail/skip per step, and always removes what it created.
//! A report never contains a URL, credential or response body.

use crate::objects::{CompletedPart, Error, MultipartUpload, ObjectKey, S3Store};
use reqwest::StatusCode;
use serde_json::{Value, json};
use std::time::Duration;

const SMALL_OBJECT: usize = 64 * 1024;
/// S3 and GCS reject non-final parts below 5 MiB.
const FIRST_PART: usize = 5 * 1024 * 1024;
const LAST_PART: usize = 257;
const PRESIGN_SECONDS: u64 = 300;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Pass,
    Fail,
    Skip,
}

#[derive(Clone, Debug)]
pub struct Check {
    pub name: &'static str,
    pub status: Status,
    pub detail: String,
}

#[derive(Default)]
pub struct Options {
    /// Browser origins that must be allowed to PUT with `Content-Type` and read `ETag`. Empty skips the CORS checks.
    pub allowed_origins: Vec<String>,
    /// An origin that must NOT receive CORS grants.
    pub denied_origin: Option<String>,
    /// Credentials that must not be allowed to write to this bucket (for example an identity with no grants). Their presigned
    /// PUT and signed DELETE must be refused. `None` skips the IAM check.
    pub unprivileged: Option<S3Store>,
    /// Waits for a 1 second presigned URL to expire (about 3 seconds). On by default in the CLI.
    pub check_expiry: bool,
}

pub struct Report {
    pub checks: Vec<Check>,
}

impl Report {
    pub fn ok(&self) -> bool {
        self.checks.iter().all(|check| check.status != Status::Fail)
    }

    pub fn to_json(&self) -> Value {
        json!({
            "ok": self.ok(),
            "checks": self.checks.iter().map(|check| json!({
                "name": check.name,
                "status": match check.status { Status::Pass => "pass", Status::Fail => "fail", Status::Skip => "skip" },
                "detail": check.detail,
            })).collect::<Vec<_>>(),
        })
    }
}

struct Run {
    checks: Vec<Check>,
}

impl Run {
    fn record(&mut self, name: &'static str, outcome: Result<String, String>) {
        let (status, detail) = match outcome {
            Ok(detail) => (Status::Pass, detail),
            Err(detail) => (Status::Fail, detail),
        };
        self.checks.push(Check { name, status, detail });
    }

    fn skip(&mut self, name: &'static str, detail: &str) {
        self.checks.push(Check { name, status: Status::Skip, detail: detail.to_owned() });
    }
}

fn pattern(len: usize, seed: u8) -> Vec<u8> {
    (0..len).map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed)).collect()
}

fn describe(error: &Error) -> String {
    match error {
        Error::AccessDenied => "access denied (401/403)".to_owned(),
        Error::Http(detail) => detail.clone(),
        other => format!("{other:?}"),
    }
}

/// The owner's unfinished uploads. The provider is asked with its prefix filter first; one that ignores the filter (MinIO) is
/// caught by also reading an unfiltered page, so a leftover upload is never missed. The bool tells whether the filter was blind.
async fn open_uploads(store: &S3Store) -> Result<(Vec<MultipartUpload>, usize, bool), String> {
    let filtered = store.list_multipart_uploads(1000, true).await.map_err(|e| describe(&e))?;
    let unfiltered = store.list_multipart_uploads(1000, false).await.map_err(|e| describe(&e))?;
    if unfiltered.truncated && unfiltered.uploads.len() == filtered.uploads.len() && filtered.uploads.is_empty() {
        return Err("the bucket holds more than 1000 unfinished uploads; run the probe against a dedicated bucket".into());
    }
    let blind = unfiltered.uploads.len() > filtered.uploads.len();
    Ok((unfiltered.uploads, unfiltered.skipped.max(filtered.skipped), blind))
}

async fn put(store: &S3Store, url: &str, body: Vec<u8>, content_type: Option<&str>) -> Result<reqwest::Response, String> {
    let mut request = store.http().put(url).body(body);
    if let Some(content_type) = content_type {
        request = request.header("content-type", content_type);
    }
    request.send().await.map_err(|_| "transport failed".to_owned())
}

fn expect_status(response: &reqwest::Response, expected: StatusCode, what: &str) -> Result<(), String> {
    if response.status() == expected { Ok(()) } else { Err(format!("{what}: expected {expected}, got {}", response.status())) }
}

/// Probes the provider behind `base` (not owner scoped). Everything is created under a throwaway owner and removed at the end.
pub async fn run(base: &S3Store, options: &Options) -> Report {
    let mut run = Run { checks: Vec::new() };
    let owner = format!("aip-probe-{}", uuid::Uuid::new_v4());
    let Ok(store) = base.for_owner(&owner) else {
        run.record("setup", Err("owner scope could not be built".into()));
        return Report { checks: run.checks };
    };
    let other = base.for_owner(&format!("aip-probe-other-{}", uuid::Uuid::new_v4())).expect("scope");
    let mut objects: Vec<ObjectKey> = Vec::new();
    let mut uploads = Vec::new();

    // 1. A presigned PUT/GET/HEAD round trip with the exact bytes, and the server-side HEAD agreeing.
    let key = ObjectKey::generate();
    objects.push(key.clone());
    let bytes = pattern(SMALL_OBJECT, 7);
    let round_trip = async {
        let url = store.presign_put_sized(&key, "application/octet-stream", bytes.len() as u64, PRESIGN_SECONDS).map_err(|e| describe(&e))?;
        let response = put(&store, &url, bytes.clone(), Some("application/octet-stream")).await?;
        expect_status(&response, StatusCode::OK, "presigned PUT")?;
        let get =
            store.http().get(store.presign_get(&key, PRESIGN_SECONDS).map_err(|e| describe(&e))?).send().await.map_err(|_| "GET transport failed")?;
        expect_status(&get, StatusCode::OK, "presigned GET")?;
        let disposition = get.headers().get("content-disposition").and_then(|v| v.to_str().ok()).unwrap_or("").to_owned();
        if disposition != "attachment" {
            return Err(format!("GET did not force attachment disposition (saw {disposition:?})"));
        }
        if get.bytes().await.map_err(|_| "GET body failed")?.as_ref() != bytes.as_slice() {
            return Err("GET returned different bytes".into());
        }
        let size = store.head_object(&key).await.map_err(|e| describe(&e))?;
        if size != Some(bytes.len() as u64) {
            return Err(format!("signed HEAD reported {size:?}"));
        }
        Ok(format!("{} bytes round trip, attachment disposition, signed HEAD agrees", bytes.len()))
    };
    run.record("put-get-head", round_trip.await);

    // 2. A tampered signature and a different body length must both be refused by the provider.
    let tamper = async {
        let mut url = store.presign_get(&key, PRESIGN_SECONDS).map_err(|e| describe(&e))?;
        url.push_str("&untrusted=1");
        let response = store.http().get(url).send().await.map_err(|_| "transport failed")?;
        if response.status() != StatusCode::FORBIDDEN {
            return Err(format!("tampered query was answered {}", response.status()));
        }
        let wrong_key = ObjectKey::generate();
        let url = store.presign_put_sized(&wrong_key, "application/octet-stream", 12, PRESIGN_SECONDS).map_err(|e| describe(&e))?;
        let response = put(&store, &url, vec![1; 13], Some("application/octet-stream")).await?;
        if response.status().is_success() {
            objects.push(wrong_key);
            return Err("a body longer than the signed length was accepted".into());
        }
        Ok(format!("tampered signature refused ({}), over-length body refused ({})", StatusCode::FORBIDDEN, response.status()))
    };
    run.record("signature-and-size-binding", tamper.await);

    // 3. A short-lived URL must stop working: expiry is judged at request time by the provider.
    if options.check_expiry {
        let expiry = async {
            let url = store.presign_get(&key, 1).map_err(|e| describe(&e))?;
            tokio::time::sleep(Duration::from_millis(3000)).await;
            let response = store.http().get(url).send().await.map_err(|_| "transport failed")?;
            if response.status().is_success() {
                return Err("a presigned URL still worked after its expiry".into());
            }
            Ok(format!("expired URL refused ({})", response.status()))
        };
        run.record("presigned-expiry", expiry.await);
    } else {
        run.skip("presigned-expiry", "disabled");
    }

    // 4. Another owner's view must not reach this key.
    let isolation = async {
        let seen = other.head_object(&key).await.map_err(|e| describe(&e))?;
        if seen.is_some() {
            return Err("another owner's view reached the object".into());
        }
        Ok("a different owner prefix does not see the object".to_owned())
    };
    run.record("owner-prefix-isolation", isolation.await);

    // 5. Multipart: two parts, complete, size oracle.
    let multipart = async {
        let upload = store.create_multipart("application/octet-stream").await.map_err(|e| describe(&e))?;
        uploads.push(upload.clone());
        objects.push(upload.key.clone());
        let mut completed = Vec::new();
        for (number, part) in [(1u16, pattern(FIRST_PART, 1)), (2u16, pattern(LAST_PART, 2))] {
            let url =
                store.presign_part_sized(&upload.key, &upload.upload_id, number, part.len() as u64, PRESIGN_SECONDS).map_err(|e| describe(&e))?;
            let response = put(&store, &url, part, None).await?;
            expect_status(&response, StatusCode::OK, "part PUT")?;
            let etag = response.headers().get("etag").and_then(|v| v.to_str().ok()).ok_or("part response carried no ETag")?.to_owned();
            completed.push(CompletedPart { number, etag });
        }
        store.complete_multipart(&upload, &completed).await.map_err(|e| describe(&e))?;
        uploads.retain(|u| u.upload_id != upload.upload_id);
        let size = store.head_object(&upload.key).await.map_err(|e| describe(&e))?;
        let expected = (FIRST_PART + LAST_PART) as u64;
        if size != Some(expected) {
            return Err(format!("completed object reported {size:?}, expected {expected}"));
        }
        Ok(format!("2 parts, {expected} bytes after complete"))
    };
    run.record("multipart-roundtrip", multipart.await);

    // 6. Interruption: a part uploaded, the upload abandoned and aborted; nothing may remain and it can no longer be completed.
    let interrupted = async {
        let upload = store.create_multipart("application/octet-stream").await.map_err(|e| describe(&e))?;
        uploads.push(upload.clone());
        let url = store.presign_part_sized(&upload.key, &upload.upload_id, 1, FIRST_PART as u64, PRESIGN_SECONDS).map_err(|e| describe(&e))?;
        let response = put(&store, &url, pattern(FIRST_PART, 9), None).await?;
        expect_status(&response, StatusCode::OK, "part PUT")?;
        let etag = response.headers().get("etag").and_then(|v| v.to_str().ok()).ok_or("part response carried no ETag")?.to_owned();
        let (listed, _, blind) = open_uploads(&store).await?;
        if !listed.iter().any(|u| u.upload_id == upload.upload_id) {
            return Err("the unfinished upload is not visible in ListMultipartUploads".into());
        }
        store.abort_multipart(&upload).await.map_err(|e| describe(&e))?;
        uploads.retain(|u| u.upload_id != upload.upload_id);
        if store.complete_multipart(&upload, &[CompletedPart { number: 1, etag }]).await.is_ok() {
            objects.push(upload.key.clone());
            return Err("an aborted upload could still be completed".into());
        }
        let (after, _, _) = open_uploads(&store).await?;
        if after.iter().any(|u| u.upload_id == upload.upload_id) {
            return Err("the aborted upload is still listed".into());
        }
        if store.head_object(&upload.key).await.map_err(|e| describe(&e))?.is_some() {
            return Err("an aborted upload left an object".into());
        }
        // A second abort is reported, not required to fail: AWS and MinIO differ (404 versus success).
        let again = match store.abort_multipart(&upload).await {
            Ok(()) => "repeat abort answered success".to_owned(),
            Err(Error::NotFound) => "repeat abort answered NotFound".to_owned(),
            Err(other) => return Err(format!("repeat abort: {}", describe(&other))),
        };
        let filter = if blind { "; provider ignores the prefix filter of ListMultipartUploads" } else { "" };
        Ok(format!("part visible while open; abort removed it, completion refused; {again}{filter}"))
    };
    run.record("multipart-interruption", interrupted.await);

    // 7. The ListObjectsV2 scan sees the owner's objects and nothing else.
    let scan = async {
        let page = store.list_objects_v2(1000, None).await.map_err(|e| describe(&e))?;
        if !page.items.iter().any(|(k, size)| *k == key && *size == bytes.len() as u64) {
            return Err("the stored object is missing from the scoped listing".into());
        }
        Ok(format!("{} objects listed under the owner prefix, {} skipped", page.items.len(), page.skipped_keys))
    };
    run.record("list-scan", scan.await);

    // 8. Credentials with no grants on the bucket.
    match &options.unprivileged {
        None => run.skip("iam-unprivileged-credentials", "no unprivileged credential supplied"),
        Some(denied) => {
            let denied = denied.for_owner(&owner).expect("scope");
            let iam = async {
                let target = ObjectKey::generate();
                let url = denied.presign_put_sized(&target, "application/octet-stream", 4, PRESIGN_SECONDS).map_err(|e| describe(&e))?;
                let response = put(&denied, &url, vec![1; 4], Some("application/octet-stream")).await?;
                if response.status().is_success() {
                    objects.push(target);
                    return Err("an unprivileged credential could write".into());
                }
                match denied.delete_object(&key).await {
                    Err(Error::AccessDenied) => {}
                    other => return Err(format!("signed delete with unprivileged credentials answered {other:?}")),
                }
                match denied.list_objects_v2(10, None).await {
                    Err(Error::AccessDenied) => {}
                    other => return Err(format!("listing with unprivileged credentials answered {:?}", other.map(|_| ()))),
                }
                if store.head_object(&key).await.map_err(|e| describe(&e))?.is_none() {
                    return Err("the object vanished after a refused delete".into());
                }
                Ok(format!("presigned PUT refused ({}), signed delete and list refused as AccessDenied", response.status()))
            };
            run.record("iam-unprivileged-credentials", iam.await);
        }
    }

    // 9. CORS: a browser needs the preflight to pass and `ETag` readable on part responses.
    if options.allowed_origins.is_empty() && options.denied_origin.is_none() {
        run.skip("cors", "no origin supplied");
    } else {
        let cors = async {
            let mut notes = Vec::new();
            for origin in &options.allowed_origins {
                let part_url = {
                    let upload = store.create_multipart("application/octet-stream").await.map_err(|e| describe(&e))?;
                    uploads.push(upload.clone());
                    objects.push(upload.key.clone());
                    let url =
                        store.presign_part_sized(&upload.key, &upload.upload_id, 1, FIRST_PART as u64, PRESIGN_SECONDS).map_err(|e| describe(&e))?;
                    (upload, url)
                };
                let preflight = store
                    .http()
                    .request(reqwest::Method::OPTIONS, &part_url.1)
                    .header("origin", origin)
                    .header("access-control-request-method", "PUT")
                    .header("access-control-request-headers", "content-type")
                    .send()
                    .await
                    .map_err(|_| "preflight transport failed")?;
                if !preflight.status().is_success() {
                    return Err(format!("preflight for an allowed origin answered {}", preflight.status()));
                }
                let allow = preflight.headers().get("access-control-allow-origin").and_then(|v| v.to_str().ok()).unwrap_or("").to_owned();
                if allow != origin.as_str() && allow != "*" {
                    return Err("preflight did not allow the configured origin".into());
                }
                let response = store
                    .http()
                    .put(&part_url.1)
                    .header("origin", origin)
                    .body(pattern(FIRST_PART, 3))
                    .send()
                    .await
                    .map_err(|_| "part PUT transport failed")?;
                expect_status(&response, StatusCode::OK, "part PUT with Origin")?;
                let exposed =
                    response.headers().get("access-control-expose-headers").and_then(|v| v.to_str().ok()).unwrap_or("").to_ascii_lowercase();
                if !exposed.split(',').any(|name| name.trim() == "etag" || name.trim() == "*") {
                    return Err("ETag is not exposed to the browser origin (multipart completion would fail in a browser)".into());
                }
                let upload = part_url.0;
                let _ = store.abort_multipart(&upload).await;
                uploads.retain(|u| u.upload_id != upload.upload_id);
                notes.push("allowed origin: preflight ok, ETag exposed");
            }
            if let Some(origin) = &options.denied_origin {
                let url =
                    store.presign_put_sized(&ObjectKey::generate(), "application/octet-stream", 4, PRESIGN_SECONDS).map_err(|e| describe(&e))?;
                let preflight = store
                    .http()
                    .request(reqwest::Method::OPTIONS, url)
                    .header("origin", origin)
                    .header("access-control-request-method", "PUT")
                    .send()
                    .await
                    .map_err(|_| "preflight transport failed")?;
                let allow = preflight.headers().get("access-control-allow-origin").and_then(|v| v.to_str().ok()).unwrap_or("");
                if allow == origin.as_str() || allow == "*" {
                    return Err("the denied origin received a CORS grant".into());
                }
                notes.push("denied origin: no grant");
            }
            Ok(notes.join("; "))
        };
        run.record("cors", cors.await);
    }

    // 10. Cleanup, then prove nothing is left (objects and unfinished uploads).
    let cleanup = async {
        for upload in uploads.drain(..) {
            match store.abort_multipart(&upload).await {
                Ok(()) | Err(Error::NotFound) => {}
                Err(e) => return Err(format!("abort during cleanup: {}", describe(&e))),
            }
        }
        for object in &objects {
            store.delete_object(object).await.map_err(|e| describe(&e))?;
        }
        let page = store.list_objects_v2(1000, None).await.map_err(|e| describe(&e))?;
        let left = page.items.len() + page.skipped_keys;
        let (open, open_skipped, _) = open_uploads(&store).await?;
        if left != 0 || !open.is_empty() || open_skipped != 0 {
            return Err(format!("{left} objects and {} unfinished uploads remain under the probe prefix", open.len() + open_skipped));
        }
        Ok("no objects and no unfinished uploads remain under the probe prefix".to_owned())
    };
    run.record("cleanup", cleanup.await);
    Report { checks: run.checks }
}
