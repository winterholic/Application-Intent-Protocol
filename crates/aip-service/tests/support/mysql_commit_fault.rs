//! Test-only, one-shot COMMIT fault for an isolated plaintext MySQL fixture.
//! Never use a shared, production, TLS, or non-loopback endpoint.
use std::{
    io,
    net::SocketAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::oneshot,
    task::JoinHandle,
};

#[derive(Clone, Copy, Debug)]
pub enum Fault {
    BeforeCommit,
    AfterCommitOk,
}

impl Fault {
    pub fn committed(self) -> bool {
        matches!(self, Self::AfterCommitOk)
    }
}

pub struct Proxy {
    pub url: String,
    listener: JoinHandle<()>,
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.listener.abort();
    }
}

struct Armed {
    fault: Fault,
    armed: AtomicBool,
    fired: Mutex<Option<oneshot::Sender<Fault>>>,
}

impl Armed {
    fn fire(&self) {
        if let Some(sender) = self.fired.lock().unwrap().take() {
            let _ = sender.send(self.fault);
        }
    }
}

// Read a complete classic-protocol packet. TCP fragmentation/coalescing does
// not change the fault boundary. The fixture only sends small packets.
async fn packet<R: AsyncRead + Unpin>(reader: &mut R) -> io::Result<Vec<u8>> {
    let mut header = [0_u8; 4];
    reader.read_exact(&mut header).await?;
    let len = usize::from(header[0]) | (usize::from(header[1]) << 8) | (usize::from(header[2]) << 16);
    if len == 0 || len > 1024 * 1024 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "unexpected fixture packet size"));
    }
    let mut frame = vec![0_u8; 4 + len];
    frame[..4].copy_from_slice(&header);
    reader.read_exact(&mut frame[4..]).await?;
    Ok(frame)
}

fn is_commit(frame: &[u8]) -> bool {
    frame.len() == 11 && frame[3] == 0 && frame[4] == 0x03 && frame[5..].eq_ignore_ascii_case(b"COMMIT")
}

fn is_commit_ok(frame: &[u8]) -> bool {
    frame.len() >= 11 && frame[3] == 1 && frame[4] == 0x00
}

async fn connection(client: TcpStream, address: SocketAddr, state: Arc<Armed>) -> io::Result<()> {
    let backend = TcpStream::connect(address).await?;
    client.set_nodelay(true)?;
    backend.set_nodelay(true)?;
    let (mut cr, mut cw) = client.into_split();
    let (mut br, mut bw) = backend.into_split();
    let awaiting_commit_ok = AtomicBool::new(false);
    let upstream = async {
        loop {
            let frame = packet(&mut cr).await?;
            if is_commit(&frame) && state.armed.swap(false, Ordering::SeqCst) {
                if matches!(state.fault, Fault::BeforeCommit) {
                    state.fire();
                    return Ok(());
                }
                awaiting_commit_ok.store(true, Ordering::SeqCst);
            }
            bw.write_all(&frame).await?;
        }
    };
    let downstream = async {
        loop {
            let frame = packet(&mut br).await?;
            if awaiting_commit_ok.swap(false, Ordering::SeqCst) {
                if !is_commit_ok(&frame) {
                    return Err(io::Error::new(io::ErrorKind::InvalidData, "fixture COMMIT did not return OK"));
                }
                state.fire();
                return Ok(());
            }
            cw.write_all(&frame).await?;
        }
    };
    // Closing both sockets also cancels the other direction. There is no
    // forwarding after the selected boundary and no synthetic success.
    tokio::select! {
        result = upstream => result,
        result = downstream => result,
    }
}

pub async fn start(raw: &str, fault: Fault) -> (Proxy, oneshot::Receiver<Fault>) {
    aip_test_support::validate_mysql_admin_url(raw).expect("isolated MySQL fixture");
    let mut url = url::Url::parse(raw).expect("fixture URL");
    assert_eq!(url.scheme(), "mysql", "only the MySQL fixture is in scope");
    assert_eq!(url.host_str(), Some("127.0.0.1"), "use the explicit IPv4 loopback fixture");
    assert!(url.query().is_none(), "use the plaintext, uncompressed fixture URL without options");
    let address = SocketAddr::from(([127, 0, 0, 1], url.port().unwrap()));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    url.set_port(Some(listener.local_addr().unwrap().port())).unwrap();
    let (sender, receiver) = oneshot::channel();
    let state = Arc::new(Armed {
        fault,
        armed: AtomicBool::new(true),
        fired: Mutex::new(Some(sender)),
    });
    let listener = tokio::spawn(async move {
        while let Ok((client, _)) = listener.accept().await {
            let state = state.clone();
            tokio::spawn(async move {
                let _ = connection(client, address, state).await;
            });
        }
    });
    (Proxy { url: url.to_string(), listener }, receiver)
}

#[test]
fn only_the_complete_commit_command_and_ok_are_recognized() {
    assert!(is_commit(b"\x07\x00\x00\x00\x03COMMIT"));
    assert!(!is_commit(b"\x07\x00\x00\x01\x03COMMIT"));
    assert!(!is_commit(b"\x07\x00\x00\x00\x16COMMIT"));
    assert!(!is_commit(b"\x06\x00\x00\x00\x03COMMI"));
    assert!(is_commit_ok(b"\x07\x00\x00\x01\x00\x00\x00\x02\x00\x00\x00"));
    assert!(!is_commit_ok(b"\x07\x00\x00\x01\xff\x00\x00\x02\x00\x00\x00"));
}
