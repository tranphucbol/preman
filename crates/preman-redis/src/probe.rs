//! Testing a connection, as `preman_sql::probe` does for a database (record 134): connect once with
//! the code a run uses, read the server's version, close. Nothing sent can change anything.

use std::time::Instant;

use preman_errors::PremanError;
use preman_tls::certs::TlsCertOptions;

use crate::address::{Address, ResolvedUrl};
use crate::client::{Connection, code_of, refused, server_label, unreachable};
use crate::reply::Reply;
use crate::{Cancel, MAX_REPLY_BYTES, connect, elapsed_ms};

/// What a TLS connection turned out to be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tls {
    /// `TLS 1.3`.
    pub version: Option<String>,
    /// The host the certificate was matched against; `None` when it was not checked.
    pub verified_host: Option<String>,
}

impl Tls {
    /// The line the test pane shows, worded as a database's (`preman_sql::TlsFacts::describe`).
    pub fn describe(&self) -> String {
        let version = self.version.as_deref().unwrap_or("TLS");
        match &self.verified_host {
            Some(host) => format!("{version}, certificate matches {host}"),
            None => format!("{version}, certificate not checked"),
        }
    }
}

/// A test that reached the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Probe {
    /// `Redis 7.4.1`, `Valkey 8.0.1`; `Redis` when the server would not say.
    pub server: String,
    /// The protocol it answers, 2 or 3.
    pub protocol: u8,
    /// `None` on a plain connection.
    pub tls: Option<Tls>,
}

/// A test's outcome and how long it took, failed or not.
#[derive(Debug)]
pub struct ProbeOutcome {
    pub duration_ms: u64,
    pub result: Result<Probe, PremanError>,
}

/// Connects to `url` once, reads the version and closes. `timeout_ms` bounds the whole
/// test, 0 leaving the limit every connect has; `cancel` resolving stops it.
pub async fn probe(
    url: &ResolvedUrl,
    tls: &TlsCertOptions,
    timeout_ms: u64,
    mut cancel: Cancel<'_>,
) -> ProbeOutcome {
    let started = Instant::now();
    let result = async {
        let address = Address::parse(url)?;
        connect(&address, timeout_ms, &mut cancel, async {
            let mut connection = Connection::open(&address, tls, MAX_REPLY_BYTES).await?;
            identify(&mut connection, &address).await?;
            Ok(Probe {
                server: connection.server,
                protocol: connection.protocol,
                tls: connection.tls,
            })
        })
        .await
    }
    .await;
    ProbeOutcome {
        duration_ms: elapsed_ms(started),
        result,
    }
}

/// Asks a server that knows no `HELLO` who it is, which is also the first thing it answers.
async fn identify(connection: &mut Connection, address: &Address) -> Result<(), PremanError> {
    const NO_LOGIN: &str = "NOAUTH";
    if connection.server.contains(' ') {
        return Ok(());
    }
    let answer = connection
        .call(&[b"INFO".to_vec(), b"server".to_vec()])
        .await
        .map_err(|cause| unreachable(address, [cause]))?;
    if let Reply::Error(error) = &answer.reply {
        return if code_of(error) == NO_LOGIN {
            Err(refused(address, error))
        } else {
            // Reached and logged in; the user may simply not call INFO.
            Ok(())
        };
    }
    let info = answer.reply.text().unwrap_or_default();
    let field = |name: &str| {
        info.lines()
            .find_map(|line| line.split_once(':').filter(|(key, _)| *key == name))
            .map(|(_, value)| value.trim())
    };
    connection.server = match field("valkey_version") {
        Some(version) => server_label(Some("valkey"), Some(version)),
        None => server_label(None, field("redis_version")),
    };
    Ok(())
}
