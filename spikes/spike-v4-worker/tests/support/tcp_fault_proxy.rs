//! Loopback TCP proxy for fault tests against a run-owned store. One mode switch at a time; the faults are one-shot or sticky as named.
use std::{
    net::SocketAddr,
    sync::{
        atomic::{AtomicBool, AtomicU8, Ordering},
        Arc,
    },
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

pub const PASS: u8 = 0;
/// The connection that sends the next request has its reply read and discarded, then is closed (applied, acknowledgement lost). One shot,
/// scoped to that connection so background monitor traffic of a driver cannot consume it.
pub const DROP_NEXT_REPLY: u8 = 1;
/// New connections are closed immediately and existing ones are closed on the next byte (endpoint down).
pub const DOWN: u8 = 2;
/// Requests are swallowed and nothing is ever answered (a silent endpoint).
pub const BLACKHOLE: u8 = 3;

pub struct Proxy {
    pub address: SocketAddr,
    mode: Arc<AtomicU8>,
}

impl Proxy {
    pub async fn start(backend: SocketAddr) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let mode = Arc::new(AtomicU8::new(PASS));
        let accept_mode = mode.clone();
        tokio::spawn(async move {
            while let Ok((client, _)) = listener.accept().await {
                if accept_mode.load(Ordering::SeqCst) == DOWN {
                    drop(client);
                    continue;
                }
                let Ok(server) = TcpStream::connect(backend).await else { continue };
                tokio::spawn(relay(client, server, accept_mode.clone()));
            }
        });
        Self { address, mode }
    }

    pub fn set(&self, mode: u8) {
        self.mode.store(mode, Ordering::SeqCst);
    }
}

async fn relay(client: TcpStream, server: TcpStream, mode: Arc<AtomicU8>) {
    let (mut client_read, mut client_write) = client.into_split();
    let (mut server_read, mut server_write) = server.into_split();
    let doomed = Arc::new(AtomicBool::new(false));
    let (upstream_mode, upstream_doomed) = (mode.clone(), doomed.clone());
    let upstream = tokio::spawn(async move {
        let mut buffer = vec![0u8; 16 * 1024];
        while let Ok(read) = client_read.read(&mut buffer).await {
            if read == 0 {
                break;
            }
            match upstream_mode.load(Ordering::SeqCst) {
                DOWN => break,
                BLACKHOLE => continue,
                _ => {}
            }
            if upstream_mode.compare_exchange(DROP_NEXT_REPLY, PASS, Ordering::SeqCst, Ordering::SeqCst).is_ok() {
                upstream_doomed.store(true, Ordering::SeqCst);
            }
            if server_write.write_all(&buffer[..read]).await.is_err() {
                break;
            }
        }
    });
    let mut buffer = vec![0u8; 64 * 1024];
    while let Ok(read) = server_read.read(&mut buffer).await {
        if read == 0 {
            break;
        }
        if doomed.load(Ordering::SeqCst) || mode.load(Ordering::SeqCst) == DOWN || client_write.write_all(&buffer[..read]).await.is_err() {
            break;
        }
    }
    upstream.abort();
    let _ = client_write.shutdown().await;
}
