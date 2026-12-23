//! One look at a cluster for a connection's test (record 137): which broker answered, how many the
//! cluster has, the topics the login can see and the TLS version, and nothing written or read.

use std::sync::{Arc, Mutex};

use preman_errors::PremanError;
use preman_sql_url::masked_broker;
use rustls::KeyLog;

use crate::client::{
    ConnectFailure, ConnectHeard, ConnectOptions, attempt, shown_brokers, timed_out,
};
use crate::topics::list_all;

/// The key log label only a TLS 1.2 handshake writes.
const TLS12_LABEL: &str = "CLIENT_RANDOM";
const TLS12: &str = "TLSv1.2";
const TLS13: &str = "TLSv1.3";

/// What a cluster said about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClusterProbe {
    /// The bootstrap broker that answered, `host:port`.
    pub reached: String,
    pub brokers: usize,
    pub topics: usize,
    /// `TLSv1.3`; absent on a plaintext listener.
    pub tls: Option<&'static str>,
}

#[derive(Debug)]
pub struct ProbeFailure {
    pub error: PremanError,
    /// A broker answered and refused the login, so the credentials are the ones to check.
    pub login_refused: bool,
}

/// rustls 0.23 tells a version only to the connection's owner, which is rskafka. The key log hears each
/// handshake, and its label alone gives the version away; the secret beside it is never kept.
#[derive(Debug, Default)]
struct TlsVersion(Mutex<Option<&'static str>>);

impl KeyLog for TlsVersion {
    fn log(&self, label: &str, _: &[u8], _: &[u8]) {
        if let Ok(mut version) = self.0.lock() {
            *version = Some(if label == TLS12_LABEL { TLS12 } else { TLS13 });
        }
    }
}

/// Connects once, lists the topics and closes.
pub async fn probe(options: ConnectOptions<'_>) -> Result<ClusterProbe, ProbeFailure> {
    let brokers = shown_brokers(&options.brokers);
    let timeout = options.timeout;
    let version = Arc::new(TlsVersion::default());
    let heard: Arc<ConnectHeard> = Arc::default();
    let key_log: Arc<dyn KeyLog> = Arc::<TlsVersion>::clone(&version);
    let client = attempt(options, Some(key_log), &heard)
        .await
        .map_err(|failure| {
            let login_refused = matches!(failure, ConnectFailure::Refused);
            let tried = heard
                .said()
                .tried
                .filter(|_| login_refused)
                .map(|broker| masked_broker(&broker));
            ProbeFailure {
                error: failure.said(tried.as_deref().unwrap_or(&brokers), timeout, &heard),
                login_refused,
            }
        })?;
    let said = heard.said();
    let topics = tokio::time::timeout(timeout, list_all(&client))
        .await
        .unwrap_or_else(|_| Err(timed_out(&brokers, timeout)))
        .map_err(|error| ProbeFailure {
            error,
            login_refused: false,
        })?;
    Ok(ClusterProbe {
        reached: said.tried.map_or(brokers, |broker| masked_broker(&broker)),
        brokers: said.brokers,
        topics: topics.len(),
        tls: version.0.lock().ok().and_then(|version| *version),
    })
}
