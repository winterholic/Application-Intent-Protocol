//! A log line must never take the service down. `eprintln!` panics on a closed stderr pipe; a panic in a job settle path stopped the
//! whole server (the FlaskBB mail recovery test closes the server's stderr after start and exposed it on Linux CI).

use std::process::{Command, Stdio};

const CHILD: &str = "AIP_LOG_LINE_CLOSED_STDERR_CHILD";

#[test]
fn log_line_survives_a_closed_stderr_pipe() {
    if std::env::var_os(CHILD).is_some() {
        // Give the parent time to drop the read end before the first write.
        std::thread::sleep(std::time::Duration::from_millis(500));
        for _ in 0..3 {
            spike_v6_transport::log_line!("{{\"event\":\"closed_stderr_probe\"}}");
        }
        return;
    }
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "log_line_survives_a_closed_stderr_pipe", "--nocapture", "--test-threads=1"])
        .env(CHILD, "1")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stderr.take());
    let status = child.wait().unwrap();
    assert!(status.success(), "a closed stderr pipe must not fail the process: {status:?}");
}
