//! An in-process WebSocket server for tests (record 152), plain or TLS. The path of the request says
//! how the server behaves:
//!
//! - `/echo` sends every message back
//! - `/push/3` sends `message 1` to `message 3`, the first ones in the same packet as the `101`
//! - `/close/4001/bye` closes with that code and reason, `/close` with neither
//! - `/drop` hangs up without a close frame
//! - `/silent` answers nothing but the close, `/stall` does not even read
//! - `/escape` sends a text that would clear a terminal, then closes with 1008 and that text
//! - `/ping` sends a ping, and the text `pong` once its pong is back
//! - `/fragments` sends one text in three frames with that ping between them
//! - `/huge/2000000` sends one text of that many bytes
//! - `/bad-utf8` sends a text that is not UTF-8, `/broken` a frame with a reserved bit set
//! - `/refuse/401` answers with that status and a body instead of a connection
//! - `/bad-accept`, `/extension` and `/protocol/NAME` answer the handshake with a wrong key, an
//!   extension, and the protocol `NAME`; `/no-protocol` picks none
//! - `/redirect/echo` sends the client to `/echo`
//!
//! After its part each of them reads on and answers the client's close. A handshake that offers
//! protocols gets the first one. The frames are written by hand, so the server cannot share a
//! mistake with the client it tests.

mod frame;
mod server;

use std::net::SocketAddr;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use tokio::sync::oneshot;

/// What the fake server serves.
#[derive(Debug, Clone, Default)]
pub struct FakeWebSocketOptions {
    /// When set, the listener speaks TLS with this certificate chain and key (PEM).
    pub tls: Option<(Vec<u8>, Vec<u8>)>,
    /// The port to listen on; 0 picks a free one.
    pub port: u16,
}

/// A message a client sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Received {
    Text(String),
    Binary(Vec<u8>),
}

/// How a client left.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Left {
    /// With a close frame: its code, when it had one, and its reason.
    Closed(Option<u16>, String),
    /// Without one.
    Dropped,
}

#[derive(Debug, Default)]
struct Seen {
    heads: Vec<String>,
    messages: Vec<Received>,
    left: Vec<Left>,
}

#[derive(Debug, Default)]
struct Log {
    seen: Mutex<Seen>,
    changed: Condvar,
}

impl Log {
    fn write(&self, change: impl FnOnce(&mut Seen)) {
        if let Ok(mut seen) = self.seen.lock() {
            change(&mut seen);
            self.changed.notify_all();
        }
    }
}

/// A running fake server. It stops when dropped.
pub struct FakeWebSocket {
    address: SocketAddr,
    scheme: &'static str,
    log: Arc<Log>,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl FakeWebSocket {
    pub fn start(options: FakeWebSocketOptions) -> std::io::Result<Self> {
        let listener = std::net::TcpListener::bind(("127.0.0.1", options.port))?;
        listener.set_nonblocking(true)?;
        let address = listener.local_addr()?;
        let acceptor = options
            .tls
            .as_ref()
            .map(|(cert, key)| server::acceptor(cert, key))
            .transpose()?;
        let scheme = if acceptor.is_some() { "wss" } else { "ws" };
        let log = Arc::new(Log::default());
        let (stop, stopped) = oneshot::channel();
        let served = Arc::clone(&log);
        let thread = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("the fake server's runtime starts");
            runtime.block_on(async move {
                let listener = tokio::net::TcpListener::from_std(listener)
                    .expect("the fake server's listener registers");
                tokio::select! {
                    () = server::serve(listener, served, acceptor) => {}
                    _ = stopped => {}
                }
            });
        });
        Ok(Self {
            address,
            scheme,
            log,
            stop: Some(stop),
            thread: Some(thread),
        })
    }

    /// The url of `path`, which starts with a slash: `ws://127.0.0.1:<port>/echo`.
    pub fn url(&self, path: &str) -> String {
        format!("{}://{}{path}", self.scheme, self.address)
    }

    /// The port it listens on.
    pub fn port(&self) -> u16 {
        self.address.port()
    }

    /// The head of every request so far, as it was sent.
    pub fn heads(&self) -> Vec<String> {
        self.read(|seen| seen.heads.clone())
    }

    /// Every message the clients sent so far.
    pub fn received(&self) -> Vec<Received> {
        self.read(|seen| seen.messages.clone())
    }

    /// How the clients left, in that order, once `count` of them have or `within` has passed.
    pub fn left(&self, count: usize, within: Duration) -> Vec<Left> {
        let Ok(seen) = self.log.seen.lock() else {
            return Vec::new();
        };
        self.log
            .changed
            .wait_timeout_while(seen, within, |seen| seen.left.len() < count)
            .map(|(seen, _)| seen.left.clone())
            .unwrap_or_default()
    }

    fn read<T: Default>(&self, read: impl FnOnce(&Seen) -> T) -> T {
        self.log
            .seen
            .lock()
            .map(|seen| read(&seen))
            .unwrap_or_default()
    }
}

impl Drop for FakeWebSocket {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
