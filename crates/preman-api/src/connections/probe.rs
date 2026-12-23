//! One test of a connection: it connects with the client a run uses, reads what the server says
//! about itself and closes. Nothing else runs on the server.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use preman_connection::{
    ConnectionFacts, ConnectionSpec, KafkaConnection, RedisConnection, RegistryFacts, SqlConnection,
};
use preman_errors::{Exit, PremanError};
use preman_kafka::probe::{ClusterProbe, ProbeFailure, probe};
use preman_kafka::registry::Registry;
use preman_kafka::{ConnectOptions, Sasl, SaslMechanism};
use preman_sql_url::{ResolvedUrl, parse, password_tokens, token_name};
use preman_tls::certs::{TlsCertLayer, TlsCertOptions, resolve_tls_certs};
use preman_workspace::connections::load_connections;
use preman_workspace::discover::{Workspace, load_preman_config};
use serde::Serialize;

use super::{Layers, URL_SCOPES, VariableSource, layers, resolve, resolve_spec, source};

/// How long a test waits for the server before it calls the connection unreachable.
const TEST_TIMEOUT_MS: u64 = 10_000;
/// The server codes that mean the credentials were refused, so the password is the one to blame.
const AUTH_CODES: [&str; 3] = ["1045", "28P01", "28000"];
/// How a Redis server's words start when the login is what it refused; the last two are what
/// servers without users say.
const REDIS_LOGIN_ERRORS: [&str; 4] = [
    "WRONGPASS",
    "NOAUTH",
    "ERR invalid password",
    "ERR Client sent AUTH",
];
const CONFIG_CERT_LABEL: &str = ".postman/preman.yaml";
const PASSWORD_FIELD: &str = "password";
const TLS_OFF: &str = "Off";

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
        (ConnectionSpec::Sql(written), ConnectionSpec::Sql(_)) => {
            test_sql(root, &layers, written, certs)
        }
        (ConnectionSpec::Kafka(written), ConnectionSpec::Kafka(resolved)) => {
            test_kafka(&layers, written, resolved, certs)
        }
        (ConnectionSpec::Redis(written), _) => test_redis(&layers, written, &certs),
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
    certs: TlsCertOptions,
) -> Result<ConnectionTest, PremanError> {
    let connections = load_connections(root)?;
    let url = ResolvedUrl::read(&written.url, |text| {
        resolve(&layers.store, text).map(|(text, _)| text)
    })?;
    let reached = Some(where_reached(url.shown()));
    let advice = url.advice();
    let outcome = block_on(preman_sql::probe(
        url,
        PathBuf::from(&connections.base_dir),
        certs,
        TEST_TIMEOUT_MS,
        Box::pin(std::future::pending()),
    ))?;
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
        Err(error) => {
            let refused = error.exit_code == Exit::Business;
            let mut detail = error.details.first().cloned();
            let code = refused.then_some(detail.as_deref()).flatten();
            let blamed = if advice.is_some() && !refused {
                password_token(&written.url)
            } else {
                blamed_in_url(&written.url, code, refused)
            };
            // The test shows one line under the message.
            if let (Some(cause), Some(advice)) = (&mut detail, advice)
                && error.details.iter().any(|line| line == advice)
            {
                *cause = format!("{cause}; {advice}");
            }
            ConnectionTest {
                duration_ms: outcome.duration_ms,
                facts: ConnectionFacts {
                    reached,
                    ..ConnectionFacts::default()
                },
                message: Some(error.message),
                ..blame(layers, blamed)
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

fn test_redis(
    layers: &Layers,
    written: &RedisConnection,
    certs: &TlsCertOptions,
) -> Result<ConnectionTest, PremanError> {
    // No advice on writing a password: Redis reads the login up to the last `@`, so no character in
    // it breaks the url.
    let url = ResolvedUrl::read(&written.url, |text| {
        resolve(&layers.store, text).map(|(text, _)| text)
    })?;
    let shown = RedisConnection {
        url: preman_redis::shown_url(&url),
    };
    let outcome = block_on(preman_redis::probe(
        &url,
        certs,
        TEST_TIMEOUT_MS,
        Box::pin(std::future::pending()),
    ))?;
    let reached = shown.place().map(str::to_owned);
    Ok(match outcome.result {
        Ok(probe) => ConnectionTest {
            ok: true,
            duration_ms: outcome.duration_ms,
            facts: ConnectionFacts {
                server: Some(probe.server),
                reached,
                tls: Some(
                    probe
                        .tls
                        .map_or_else(|| TLS_OFF.to_owned(), |tls| tls.describe()),
                ),
                ..ConnectionFacts::default()
            },
            ..ConnectionTest::default()
        },
        Err(error) => {
            let detail = error.details.first().cloned();
            let blamed = blamed_in_redis(written, error.exit_code, detail.as_deref());
            ConnectionTest {
                duration_ms: outcome.duration_ms,
                facts: ConnectionFacts {
                    reached,
                    ..ConnectionFacts::default()
                },
                message: Some(error.message),
                ..blame(layers, blamed)
            }
            .with_detail(detail)
        }
    })
}

/// A refused login points at the password, a server that did not answer at its host.
fn blamed_in_redis(
    written: &RedisConnection,
    code: Exit,
    words: Option<&str>,
) -> Option<(&'static str, String)> {
    let login_refused = words.is_some_and(|words| {
        REDIS_LOGIN_ERRORS
            .iter()
            .any(|refusal| words.starts_with(refusal))
    });
    let (field, text) = match code {
        Exit::Business if login_refused => (PASSWORD_FIELD, written.password()),
        Exit::Transport => ("host", written.host()),
        _ => return None,
    };
    text.and_then(token_name)
        .map(|token| (field, token.to_owned()))
}
