//! RT-08 against a real S3-compatible server (MinIO, TLS): the provider probe, least-privilege credentials, credential
//! disable and revocation versus presigned-URL expiry. Run through `scripts/test-minio-object-storage.sh` (`AIP_MINIO_ONLY=probe`);
//! the tests drive `mc admin` through `AIP_MINIO_MC` so they can create and revoke identities mid-test.

use aip_execution::objects::{Error, ObjectKey, S3Config, S3Store, owner_prefix};
use aip_execution::provider_probe::{self, Options, Status};
use std::io::Write;
use std::process::{Command, Stdio};
use std::{env, fs};

struct Fixture {
    endpoint: String,
    bucket: String,
    root_access: String,
    root_secret: String,
    ca: Vec<u8>,
    mc: Vec<String>,
    alias: String,
}

fn var(name: &str) -> String {
    env::var(name).unwrap_or_else(|_| panic!("live MinIO test requires {name}"))
}

fn fixture() -> Fixture {
    Fixture {
        endpoint: var("AIP_MINIO_ENDPOINT"),
        bucket: var("AIP_MINIO_BUCKET"),
        root_access: var("AIP_MINIO_ACCESS_KEY"),
        root_secret: var("AIP_MINIO_SECRET_KEY"),
        ca: fs::read(var("AIP_MINIO_CA_PEM")).expect("read the test CA"),
        mc: var("AIP_MINIO_MC").split_whitespace().map(str::to_owned).collect(),
        alias: env::var("AIP_MINIO_ALIAS").unwrap_or_else(|_| "aip-test".into()),
    }
}

impl Fixture {
    fn store(&self, access: &str, secret: &str) -> S3Store {
        S3Store::new(S3Config::new(&self.endpoint, &self.bucket, "us-east-1", access, secret).with_root_certificate_pem(&self.ca)).unwrap()
    }

    fn root(&self) -> S3Store {
        self.store(&self.root_access, &self.root_secret)
    }

    /// `mc <args>`; `stdin` is passed for `/dev/stdin` policy files. Panics with mc's stderr on failure.
    fn mc(&self, args: &[&str], stdin: Option<&str>) -> String {
        let mut command = Command::new(&self.mc[0]);
        command
            .args(&self.mc[1..])
            .args(args)
            .stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().expect("run mc");
        if let Some(text) = stdin {
            child.stdin.take().unwrap().write_all(text.as_bytes()).unwrap();
        }
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "mc {args:?} failed: {}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8_lossy(&output.stdout).into_owned()
    }
}

/// A name unique to this run; MinIO access keys are at most 20 characters, so the random part is short.
fn unique(prefix: &str) -> String {
    format!("{prefix}{}", &uuid::Uuid::new_v4().simple().to_string()[..8])
}

/// Secrets must be 8 to 40 characters.
fn secret_value() -> String {
    format!("s{}", &uuid::Uuid::new_v4().simple().to_string()[..20])
}

#[tokio::test]
#[ignore = "run through scripts/test-minio-object-storage.sh with AIP_MINIO_ONLY=probe"]
async fn probe_passes_against_minio_with_cors_and_an_unprivileged_identity() {
    let f = fixture();
    // A user with no policy can sign requests but is allowed nothing: the IAM negative the probe needs.
    let (access, secret) = (unique("nopol"), secret_value());
    f.mc(&["admin", "user", "add", &f.alias, &access, &secret], None);
    let report = provider_probe::run(
        &f.root(),
        &Options {
            allowed_origins: vec!["https://app.example.test".into()],
            denied_origin: Some("https://evil.example.test".into()),
            unprivileged: Some(f.store(&access, &secret)),
            check_expiry: true,
        },
    )
    .await;
    f.mc(&["admin", "user", "rm", &f.alias, &access], None);
    let json = report.to_json();
    assert!(report.ok(), "{json:#}");
    let names: Vec<_> = report.checks.iter().map(|c| (c.name, c.status.clone())).collect();
    for required in [
        "put-get-head",
        "signature-and-size-binding",
        "presigned-expiry",
        "owner-prefix-isolation",
        "multipart-roundtrip",
        "multipart-interruption",
        "list-scan",
        "iam-unprivileged-credentials",
        "cors",
        "cleanup",
    ] {
        assert!(names.contains(&(required, Status::Pass)), "{required} did not pass: {json:#}");
    }
    let text = json.to_string();
    for secret_like in [&secret, &f.root_secret] {
        assert!(!text.contains(secret_like.as_str()), "a report must not carry credentials");
    }
    assert!(!text.contains("X-Amz-Signature"), "a report must not carry a presigned URL");
}

#[tokio::test]
#[ignore = "run through scripts/test-minio-object-storage.sh with AIP_MINIO_ONLY=probe"]
async fn probe_reports_a_missing_cors_exposure_and_a_missing_grant_as_failures() {
    let f = fixture();
    // The fixture allows only https://app.example.test; any other origin must be reported as not granted.
    let report = provider_probe::run(
        &f.root(),
        &Options { allowed_origins: vec!["https://other.example.test".into()], denied_origin: None, unprivileged: None, check_expiry: false },
    )
    .await;
    let cors = report.checks.iter().find(|c| c.name == "cors").unwrap();
    assert_eq!(cors.status, Status::Fail, "{:?}", cors.detail);
    assert!(!report.ok());
    let cleanup = report.checks.iter().find(|c| c.name == "cleanup").unwrap();
    assert_eq!(cleanup.status, Status::Pass, "cleanup still runs after a failed check: {:?}", cleanup.detail);
    assert_eq!(report.checks.iter().find(|c| c.name == "iam-unprivileged-credentials").unwrap().status, Status::Skip);
}

#[tokio::test]
#[ignore = "run through scripts/test-minio-object-storage.sh with AIP_MINIO_ONLY=probe"]
async fn least_privilege_credentials_reach_only_their_owner_prefix() {
    let f = fixture();
    let owner = unique("iam-owner-");
    let foreign = unique("iam-foreign-");
    let prefix = owner_prefix(&owner).unwrap();
    let policy = format!(
        r#"{{"Version":"2012-10-17","Statement":[
            {{"Effect":"Allow","Action":["s3:PutObject","s3:GetObject","s3:DeleteObject","s3:AbortMultipartUpload","s3:ListMultipartUploadParts"],"Resource":["arn:aws:s3:::{b}/{p}/*"]}},
            {{"Effect":"Allow","Action":["s3:ListBucket"],"Resource":["arn:aws:s3:::{b}"],"Condition":{{"StringLike":{{"s3:prefix":["{p}/*"]}}}}}},
            {{"Effect":"Allow","Action":["s3:ListBucketMultipartUploads"],"Resource":["arn:aws:s3:::{b}"]}}
        ]}}"#,
        b = f.bucket,
        p = prefix
    );
    let policy_name = unique("aippfx");
    f.mc(&["admin", "policy", "create", &f.alias, &policy_name, "/dev/stdin"], Some(&policy));
    let (access, secret) = (unique("pfxu"), secret_value());
    f.mc(&["admin", "user", "add", &f.alias, &access, &secret], None);
    f.mc(&["admin", "policy", "attach", &f.alias, &policy_name, "--user", &access], None);
    let restricted = f.store(&access, &secret);

    // Inside the granted prefix: the whole object lifecycle, including multipart and listing.
    let own = restricted.for_owner(&owner).unwrap();
    let key = ObjectKey::generate();
    let client = reqwest::Client::builder().add_root_certificate(reqwest::Certificate::from_pem(&f.ca).unwrap()).no_proxy().build().unwrap();
    let url = own.presign_put_sized(&key, "application/octet-stream", 5, 300).unwrap();
    assert!(client.put(&url).header("content-type", "application/octet-stream").body(vec![1u8; 5]).send().await.unwrap().status().is_success());
    assert_eq!(own.head_object(&key).await.unwrap(), Some(5));
    assert_eq!(own.list_objects_v2(10, None).await.unwrap().items.len(), 1);
    let upload = own.create_multipart("application/octet-stream").await.unwrap();
    assert_eq!(own.list_multipart_uploads(10, false).await.unwrap().uploads.len(), 1);
    own.abort_multipart(&upload).await.unwrap();

    // Outside it: the provider refuses every action and AIP reports a permission failure, not an outage or NotFound.
    let other = restricted.for_owner(&foreign).unwrap();
    let denied_url = other.presign_put_sized(&ObjectKey::generate(), "application/octet-stream", 5, 300).unwrap();
    assert_eq!(client.put(&denied_url).header("content-type", "application/octet-stream").body(vec![1u8; 5]).send().await.unwrap().status(), 403);
    assert!(matches!(other.head_object(&key).await, Err(Error::AccessDenied)), "head outside the prefix");
    assert!(matches!(other.delete_object(&key).await, Err(Error::AccessDenied)), "delete outside the prefix");
    assert!(matches!(other.list_objects_v2(10, None).await, Err(Error::AccessDenied)), "list outside the prefix");
    assert!(matches!(other.create_multipart("application/octet-stream").await, Err(Error::AccessDenied)), "multipart outside the prefix");

    // The administrator's view still sees only the one object and cleans it.
    assert!(own.delete_object(&key).await.unwrap());
    f.mc(&["admin", "user", "rm", &f.alias, &access], None);
    f.mc(&["admin", "policy", "rm", &f.alias, &policy_name], None);
}

#[tokio::test]
#[ignore = "run through scripts/test-minio-object-storage.sh with AIP_MINIO_ONLY=probe"]
async fn credential_state_overrides_the_presigned_url_lifetime() {
    let f = fixture();
    let owner = unique("expiry-owner-");
    let client = reqwest::Client::builder().add_root_certificate(reqwest::Certificate::from_pem(&f.ca).unwrap()).no_proxy().build().unwrap();
    let root_view = f.root().for_owner(&owner).unwrap();
    let key = ObjectKey::generate();
    let seed = root_view.presign_put_sized(&key, "application/octet-stream", 3, 300).unwrap();
    assert!(client.put(&seed).header("content-type", "application/octet-stream").body(vec![7u8; 3]).send().await.unwrap().status().is_success());

    // Disabling the owning identity stops a 300 second URL at once and re-enabling restores it: URL expiry never outlives the
    // credential's state. (MinIO refuses access keys that expire in under 16 minutes, so expiry itself is not waited for here.)
    let (owner_user, owner_secret) = (unique("dsbl"), secret_value());
    f.mc(&["admin", "user", "add", &f.alias, &owner_user, &owner_secret], None);
    f.mc(&["admin", "policy", "attach", &f.alias, "readwrite", "--user", &owner_user], None);
    let scoped = f.store(&owner_user, &owner_secret).for_owner(&owner).unwrap();
    let url = scoped.presign_get(&key, 300).unwrap();
    assert_eq!(client.get(&url).send().await.unwrap().status(), 200, "valid while the identity is enabled");
    f.mc(&["admin", "user", "disable", &f.alias, &owner_user], None);
    let after = client.get(&url).send().await.unwrap().status();
    assert!(after == 403 || after == 400, "an unexpired URL of a disabled identity must fail, got {after}");
    assert!(matches!(scoped.head_object(&key).await, Err(Error::AccessDenied)), "server-side calls of a disabled identity are a permission failure");
    f.mc(&["admin", "user", "enable", &f.alias, &owner_user], None);
    assert_eq!(client.get(&url).send().await.unwrap().status(), 200, "re-enabling restores the same outstanding URL");
    f.mc(&["admin", "user", "rm", &f.alias, &owner_user], None);

    // Revocation: delete the access key while a 300 second URL is outstanding; the URL stops working at once, which is the
    // provider-side revoke AIP cannot do for an already signed URL by itself.
    let (revoked, revoked_secret) = (unique("rvkd"), secret_value());
    f.mc(&["admin", "accesskey", "create", &f.alias, "--access-key", &revoked, "--secret-key", &revoked_secret], None);
    let view = f.store(&revoked, &revoked_secret).for_owner(&owner).unwrap();
    let url = view.presign_get(&key, 300).unwrap();
    assert_eq!(client.get(&url).send().await.unwrap().status(), 200);
    f.mc(&["admin", "accesskey", "rm", &f.alias, &revoked], None);
    let after = client.get(&url).send().await.unwrap().status();
    assert!(after == 403 || after == 400, "a URL signed by a revoked credential must fail, got {after}");

    // The owner's own revoke in AIP does not touch the provider: the object and its signed URL stay valid for the root view.
    assert_eq!(root_view.head_object(&key).await.unwrap(), Some(3));
    assert!(root_view.delete_object(&key).await.unwrap());
}
