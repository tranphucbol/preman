//! One test of a connection: it connects with the client a run uses, reads what the server says
//! about itself and closes. Nothing else runs on the server.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use preman_connection::{
    ConnectionFacts, ConnectionSpec, KafkaConnection, RegistryFacts, SqlConnection,
};
use preman_errors::{Exit, PremanError};
use preman_kafka::probe::{ClusterProbe, ProbeFailure, probe};
use preman_kafka::registry::Registry;
use preman_kafka::{ConnectOptions, Sasl, SaslMechanism};
use preman_sql_url::{
    Database, masked_login, parse, password_tokens, shown_parts, token_name, without_passwords,
};
use preman_tls::certs::{TlsCertLayer, TlsCertOptions, resolve_tls_certs};
use preman_workspace::connections::load_connections;
use preman_workspace::discover::{Workspace, load_preman_config};
use serde::Serialize;

use super::{Layers, URL_SCOPES, VariableSource, layers, resolve, resolve_spec, source};

/// How long a test waits for the server before it calls the connection unreachable.
const TEST_TIMEOUT_MS: u64 = 10_000;
/// The server codes that mean the credentials were refused, so the password is the one to blame.
const AUTH_CODES: [&str; 3] = ["1045", "28P01", "28000"];
const CONFIG_CERT_LABEL: &str = ".postman/preman.yaml";
const PASSWORD_FIELD: &str = "password";
const TLS_OFF: &str = "Off";
const UNESCAPED_PASSWORD: &str =
    "write @ / ? # and & in a user name or password as %40 %2F %3F %23 and %26";

/// What one test of a connection found.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionTest {
    pub ok: bool,
    pub duration_ms: u64,
    #[serde(flatten)]
    pub facts: ConnectionFacts,
    /// The server's message, or why it could not be reached.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// The line under the message: the server's code (`MySQL 1045, SQLSTATE 28000`) when it
    /// refused, the cause when it was not reached.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// The field a failure points at when a variable fills it: `password`, `host`, `brokers`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variable: Option<VariableSource>,
}

/// Connects once to `spec` read in `environment`. `certs` is what the command line gave; the
/// workspace's own certificates come under it, the way a run layers them.
pub fn test(
    root: &str,
    spec: &ConnectionSpec,
    environment: Option<&str>,
    certs: Option<TlsCertLayer>,
) -> Result<ConnectionTest, PremanError> {
    let layers = layers(root, environment)?;
    let (resolved, missing) = resolve_spec(&layers.store, spec)?;
    if let Some(token) = missing.first() {
        let where_ = layers.env.as_ref().map_or_else(
            || "with no environment selected".to_owned(),
            |env| format!("in {}", env.name),
        );
        return Ok(ConnectionTest {
            message: Some(format!("{token} is not set {where_}")),
            variable: Some(source(&layers, &layers.store, &URL_SCOPES, token)),
            ..ConnectionTest::default()
        });
    }
    let certs = certificates(&layers.ws, certs)?;
    match (spec, &resolved) {
        (ConnectionSpec::Sql(written), ConnectionSpec::Sql(resolved)) => {
            test_sql(root, &layers, written, &resolved.url, certs)
        }
        (ConnectionSpec::Kafka(written), ConnectionSpec::Kafka(resolved)) => {
            test_kafka(&layers, written, resolved, certs)
        }
        _ => Err(spec
            .check()
            .err()
            .unwrap_or_else(|| PremanError::new("preman cannot test this connection"))),
    }
}

fn certificates(
    ws: &Workspace,
    flags: Option<TlsCertLayer>,
) -> Result<TlsCertOptions, PremanError> {
    let config = load_preman_config(ws)?.map(|config| TlsCertLayer {
        label: CONFIG_CERT_LABEL.to_owned(),
        input: config.tls_input(),
        base_dir: config.base_dir,
    });
    resolve_tls_certs(&flags.into_iter().chain(config).collect::<Vec<_>>())
}

fn block_on<T>(work: impl Future<Output = T>) -> Result<T, PremanError> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| {
            PremanError::new("could not start the connection test")
                .with_details([error.to_string()])
        })?;
    Ok(runtime.block_on(work))
}

fn blame(layers: &Layers, blamed: Option<(&'static str, String)>) -> ConnectionTest {
    ConnectionTest {
        field: blamed.as_ref().map(|(field, _)| *field),
        variable: blamed.map(|(_, token)| source(layers, &layers.store, &URL_SCOPES, &token)),
        ..ConnectionTest::default()
    }
}

/// The url of a test as it may be shown. The passwords are masked before the variables are read,
/// so a value with an `&` or an `@` in it cannot spill out of its mask.
fn shown_url(layers: &Layers, written: &str) -> Result<String, PremanError> {
    let is_empty =
        |text: &str| resolve(&layers.store, text).is_ok_and(|(value, _)| value.is_empty());
    let (safe, _) = resolve(&layers.store, &without_passwords(written, is_empty))?;
    Ok(masked_login(&safe))
}

/// Where the test went: the TLS facts read on their own row, so the query that asked for them is
/// left off.
fn where_reached(shown: &str) -> String {
    shown
        .split_once('?')
        .map_or(shown, |(server, _)| server)
        .to_owned()
}

fn password_token(url: &str) -> Option<(&'static str, String)> {
    let token = password_tokens(url).into_iter().next()?;
    Some((PASSWORD_FIELD, token))
}

/// The url field a failure of `code` points at, and the variable that fills it in `url`.
fn blamed_in_url(url: &str, code: Option<&str>, refused: bool) -> Option<(&'static str, String)> {
    let parts = parse(url)?;
    let credentials = code.is_some_and(|code| AUTH_CODES.iter().any(|auth| code.contains(auth)));
    let field = if credentials {
        (PASSWORD_FIELD, &parts.password)
    } else if !refused {
        ("host", &parts.host)
    } else {
        return None;
    };
    token_name(field.1).map(|token| (field.0, token.to_owned()))
}

fn test_sql(
    root: &str,
    layers: &Layers,
    written: &SqlConnection,
    resolved: &str,
    certs: TlsCertOptions,
) -> Result<ConnectionTest, PremanError> {
    let connections = load_connections(root)?;
    let outcome = block_on(preman_sql::probe(
        resolved.to_owned(),
        PathBuf::from(&connections.base_dir),
        certs,
        TEST_TIMEOUT_MS,
        Box::pin(std::future::pending()),
    ))?;
    let shown = shown_url(layers, &written.url)?;
    let reached = Some(where_reached(&shown));
    // The driver split the password too, and its words may quote a piece of it.
    let split_wrong = shown_parts(resolved).is_none() || masked_login(resolved) != shown;
    Ok(match outcome.result {
        Ok(probe) => ConnectionTest {
            ok: true,
            duration_ms: outcome.duration_ms,
            facts: ConnectionFacts {
                server: Some(probe.server),
                reached,
                tls: probe.tls.as_ref().map(preman_sql::TlsFacts::describe),
                ..ConnectionFacts::default()
            },
            ..ConnectionTest::default()
        },
        Err(_) if split_wrong => ConnectionTest {
            duration_ms: outcome.duration_ms,
            facts: ConnectionFacts {
                reached,
                ..ConnectionFacts::default()
            },
            message: Some(format!(
                "could not connect to {} at {shown}",
                Database::of_url(resolved).map_or("the database", Database::label)
            )),
            detail: Some(UNESCAPED_PASSWORD.to_owned()),
            ..blame(layers, password_token(&written.url))
        },
        Err(error) => {
            let refused = error.exit_code == Exit::Business;
            let detail = error.details.first().cloned();
            let code = refused.then_some(detail.as_deref()).flatten();
            ConnectionTest {
                duration_ms: outcome.duration_ms,
                facts: ConnectionFacts {
                    reached,
                    ..ConnectionFacts::default()
                },
                message: Some(error.message),
                ..blame(layers, blamed_in_url(&written.url, code, refused))
            }
            .with_detail(detail)
        }
    })
}

impl ConnectionTest {
    fn with_detail(mut self, detail: Option<String>) -> Self {
        self.detail = detail;
        self
    }
}

fn test_kafka(
    layers: &Layers,
    written: &KafkaConnection,
    resolved: &KafkaConnection,
    mut certs: TlsCertOptions,
) -> Result<ConnectionTest, PremanError> {
    ConnectionSpec::Kafka(resolved.clone()).check()?;
    let sasl = resolved
        .sasl
        .as_ref()
        .map(|sasl| {
            let mechanism = sasl.mechanism.trim().to_lowercase();
            SaslMechanism::parse(&mechanism)
                .map(|mechanism| Sasl {
                    mechanism,
                    username: sasl.username.clone(),
                    password: sasl.password.clone(),
                })
                .ok_or_else(|| {
                    PremanError::new(format!("SASL mechanism \"{mechanism}\" is not supported"))
                })
        })
        .transpose()?;
    certs.insecure |= !resolved.strict_ssl;
    let started = Instant::now();
    let (probed, registry) = block_on(async {
        let probed = probe(ConnectOptions {
            brokers: resolved.broker_list(),
            tls: resolved.secure_connection.then_some(&certs),
            sasl,
            timeout: Duration::from_millis(TEST_TIMEOUT_MS),
        })
        .await;
        let registry = match &resolved.schema_registry {
            Some(registry) if probed.is_ok() => Some(ask_registry(&registry.url, &certs).await),
            _ => None,
        };
        (probed, registry)
    })?;
    let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    Ok(match probed {
        Ok(cluster) => ConnectionTest {
            ok: true,
            duration_ms,
            facts: ConnectionFacts {
                schema_registry: registry,
                ..cluster_facts(cluster, resolved.secure_connection, certs.insecure)
            },
            ..ConnectionTest::default()
        },
        Err(ProbeFailure {
            error,
            login_refused,
        }) => ConnectionTest {
            duration_ms,
            message: Some(error.message),
            detail: (!error.details.is_empty()).then(|| error.details.join(": ")),
            ..blame(layers, blamed_in_cluster(written, login_refused))
        },
    })
}

fn cluster_facts(cluster: ClusterProbe, secure: bool, insecure: bool) -> ConnectionFacts {
    let certificate = if insecure {
        "certificate not checked"
    } else {
        "certificate verified"
    };
    ConnectionFacts {
        reached: Some(cluster.reached),
        brokers: Some(cluster.brokers),
        topics: Some(cluster.topics),
        tls: Some(match (secure, cluster.tls) {
            (false, _) => TLS_OFF.to_owned(),
            (true, version) => format!("{}, {certificate}", version.unwrap_or("TLS")),
        }),
        ..ConnectionFacts::default()
    }
}

async fn ask_registry(url: &str, certs: &TlsCertOptions) -> RegistryFacts {
    let registry = Registry {
        url,
        tls_certs: certs,
        timeout_ms: TEST_TIMEOUT_MS,
    };
    match registry.subjects().await {
        Ok(subjects) => RegistryFacts {
            ok: true,
            subjects: Some(subjects),
            ..RegistryFacts::default()
        },
        Err(error) => RegistryFacts {
            message: Some(error.message),
            detail: error.details.first().cloned(),
            ..RegistryFacts::default()
        },
    }
}

/// A refused login points at the password, a cluster that did not answer at its brokers.
fn blamed_in_cluster(written: &KafkaConnection, refused: bool) -> Option<(&'static str, String)> {
    let (field, token) = if refused {
        (PASSWORD_FIELD, written.password().and_then(token_name))
    } else {
        (
            "brokers",
            written.brokers.iter().find_map(|broker| token_name(broker)),
        )
    };
    token.map(|token| (field, token.to_owned()))
}
