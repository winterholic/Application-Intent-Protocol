// Kept out of objects.rs on purpose: the quota lock is an flock on an open file description, and a forked
// child inherits every descriptor of this process until it execs. Spawned from objects.rs, the child briefly
// held lock descriptors of sibling tests and made their next non-blocking acquire fail with Capacity (seen on
// Linux CI). This binary only ever runs these two tests, and the no-op helper below opens no store.
use aip_execution::objects::{Error, LocalConfig, LocalStore, ObjectKey};

fn temp_dir() -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!("aip-objects-{}-{}", std::process::id(), uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&path).unwrap();
    path
}

fn object_entries(path: &std::path::Path) -> usize {
    std::fs::read_dir(path).unwrap().filter_map(Result::ok).filter(|entry| entry.file_name() != ".quota-lock").count()
}

#[test]
fn http03_child_stage_helper() {
    // Normal test run is a no-op; only the parent test provides these two
    // private paths to this exact re-executed test binary.
    let Some(root) = std::env::var_os("AIP_HTTP03_TEST_CHILD_ROOT") else { return };
    let ready = std::path::PathBuf::from(std::env::var_os("AIP_HTTP03_TEST_CHILD_READY").unwrap());
    let root = std::path::PathBuf::from(root);
    assert_eq!(ready.parent(), root.parent());
    let store = LocalStore::new(LocalConfig::new(root).with_owner_quota(8, 2)).unwrap();
    let mut upload = store.begin_upload("application/octet-stream").unwrap();
    upload.write_chunk(b"pend").unwrap();
    std::fs::write(ready, upload.key().as_str()).unwrap();
    // Keep the upload and OS quota lock live until the parent kills only this
    // child process. Normal Drop is intentionally not exercised.
    std::thread::sleep(std::time::Duration::from_secs(30));
    drop(upload);
}

#[test]
#[cfg(unix)]
fn http03_abrupt_process_exit_reclaims_only_generated_stage_after_lock_release() {
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};
    struct ChildGuard(Child);
    impl Drop for ChildGuard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    let dir = temp_dir();
    let root = dir.join("objects");
    let ready = dir.join("ready");
    let store = LocalStore::new(LocalConfig::new(&root).with_owner_quota(8, 2)).unwrap();
    let (committed, old) = store.put(&b"keep"[..], "text/plain").unwrap();

    let exe = std::env::current_exe().unwrap();
    let child = Command::new(exe)
        .args(["--exact", "http03_child_stage_helper", "--nocapture"])
        .env("AIP_HTTP03_TEST_CHILD_ROOT", &root)
        .env("AIP_HTTP03_TEST_CHILD_READY", &ready)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut guard = ChildGuard(child);
    let deadline = Instant::now() + Duration::from_secs(5);
    let id = loop {
        if let Ok(value) = std::fs::read_to_string(&ready)
            && let Ok(id) = ObjectKey::parse(&value)
        {
            break id;
        }
        assert!(guard.0.try_wait().unwrap().is_none(), "child stopped before staging");
        assert!(Instant::now() < deadline, "child did not stage before deadline");
        std::thread::sleep(Duration::from_millis(10));
    };
    let stages = || std::fs::read_dir(&root).unwrap().map(|e| e.unwrap()).filter(|e| e.file_name().to_string_lossy().starts_with(".stage-")).count();
    assert_eq!(stages(), 1);
    assert_eq!(store.stat(&id).unwrap(), None);
    assert!(matches!(store.begin_upload("text/plain"), Err(Error::Capacity)));
    assert_eq!(stages(), 1, "active owner stage must not be reaped");

    guard.0.kill().unwrap();
    assert!(!guard.0.wait().unwrap().success());
    assert_eq!(stages(), 1, "no Drop after abrupt child termination");
    assert_eq!(store.stat(&id).unwrap(), None, "interrupted bytes are not an object");
    // The next same-owner upload obtains the released lock, reclaims the
    // unpublished stage, and uses the remaining exact quota without leakage.
    let (next, metadata) = store.put(&b"okay"[..], "text/plain").unwrap();
    assert_eq!(metadata.size, 4);
    assert_eq!(stages(), 0);
    assert_eq!(object_entries(&root), 2);
    assert_eq!(store.stat(&committed).unwrap().unwrap(), old);
    let mut bytes = Vec::new();
    store.get(&committed, &mut bytes).unwrap();
    assert_eq!(bytes, b"keep");
    bytes.clear();
    store.get(&next, &mut bytes).unwrap();
    assert_eq!(bytes, b"okay");
    assert!(matches!(store.begin_upload("text/plain"), Err(Error::QuotaExceeded)));
    std::fs::remove_dir_all(dir).unwrap();
}
