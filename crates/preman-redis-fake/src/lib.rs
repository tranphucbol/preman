//! An in-process Redis server for tests (record 138): strings, lists, sets, hashes, transactions
//! and a login, over RESP3 or RESP2, plain or TLS, all kept in memory.
//!
//! It is not Redis. Nothing expires, nobody can subscribe, every database but the selected one is
//! ignored, and a reply it has no command for is one a test hands it word for word
//! ([`FakeRedisOptions::canned`]). It exists so preman's Redis tests run without Docker and
//! without a server.

mod server;

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use tokio::sync::oneshot;

use server::State;

/// What the fake server serves.
#[derive(Debug, Clone, Default)]
pub struct FakeRedisOptions {
    /// When set, a connection must log in as this user and password. The user `default` may also
    /// log in with the password alone.
    pub login: Option<(String, String)>,
    /// When set, the listener speaks TLS with this certificate chain and key (PEM).
    pub tls: Option<(Vec<u8>, Vec<u8>)>,
    /// Answers as Redis 5 does: no `HELLO` and no `ACL`, one password and no users.
    pub resp2_only: bool,
    /// Commands answered with these bytes as they are: the command's words joined by one space,
    /// then the raw reply, an empty one hanging up. They come before the commands the fake knows.
    pub canned: Vec<(String, Vec<u8>)>,
    /// Answers as a node of a Redis Cluster does: `ASKING` is known and only database 0 is there.
    /// Which keys other nodes hold is told with [`FakeRedis::reply`], once their ports are known.
    pub cluster: bool,
    /// Commands, by their first word, that are never answered.
    pub stalled: Vec<String>,
    /// The port to listen on; 0 picks a free one.
    pub port: u16,
}

/// A running fake server. It stops when dropped.
pub struct FakeRedis {
    address: SocketAddr,
    state: Arc<Mutex<State>>,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl FakeRedis {
    pub fn start(options: FakeRedisOptions) -> std::io::Result<Self> {
        let listener = std::net::TcpListener::bind(("127.0.0.1", options.port))?;
        listener.set_nonblocking(true)?;
        let address = listener.local_addr()?;
        let acceptor = options
            .tls
            .as_ref()
            .map(|(cert, key)| server::acceptor(cert, key))
            .transpose()?;
        let state = Arc::new(Mutex::new(State::new(options)));
        let (stop, stopped) = oneshot::channel();
        let served = Arc::clone(&state);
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
            state,
            stop: Some(stop),
            thread: Some(thread),
        })
    }

    /// `127.0.0.1:<port>`.
    pub fn address(&self) -> String {
        self.address.to_string()
    }

    /// The port it listens on.
    pub fn port(&self) -> u16 {
        self.address.port()
    }

    /// From now on answers `line` with these bytes, as [`FakeRedisOptions::canned`] does.
    pub fn reply(&self, line: &str, raw: impl Into<Vec<u8>>) {
        if let Ok(mut state) = self.state.lock() {
            state.options.canned.push((line.to_owned(), raw.into()));
        }
    }

    /// Answers `line` with these bytes unless `ASKING` came right before it, as a node that a slot
    /// is being moved to does.
    pub fn reply_unless_asked(&self, line: &str, raw: impl Into<Vec<u8>>) {
        if let Ok(mut state) = self.state.lock() {
            state.importing.push((line.to_owned(), raw.into()));
        }
    }

    /// Every command received so far, its words joined by one space, the ones a client sends to
    /// log in and greet included.
    pub fn received(&self) -> Vec<String> {
        self.state
            .lock()
            .map(|state| state.received.clone())
            .unwrap_or_default()
    }
}

impl Drop for FakeRedis {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
