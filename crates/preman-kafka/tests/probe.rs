//! A connection's test against the in-process fake broker (record 137).

use std::path::PathBuf;
use std::time::Duration;

use preman_errors::Exit;
use preman_kafka::probe::probe;
use preman_kafka::registry::Registry;
use preman_kafka::{ConnectOptions, Sasl, SaslMechanism};
use preman_kafka_fake::{FakeBroker, FakeBrokerOptions, FakeRegistry};
use preman_tls::certs::TlsCertOptions;

const TIMEOUT: Duration = Duration::from_secs(5);
const SHORT_TIMEOUT: Duration = Duration::from_millis(800);

fn broker(options: FakeBrokerOptions) -> FakeBroker {
    FakeBroker::start(FakeBrokerOptions {
        topics: vec![("orders".to_owned(), 3), ("refunds".to_owned(), 1)],
        ..options
    })
    .expect("the fake broker starts")
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime")
}

fn options<'a>(address: String, tls: Option<&'a TlsCertOptions>) -> ConnectOptions<'a> {
    ConnectOptions {
        brokers: vec![address],
        tls,
        sasl: None,
        timeout: TIMEOUT,
    }
}

fn ssl(name: &str) -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/ssl")
        .join(name);
    std::fs::read(path).expect("fixture certificate")
}

#[test]
fn given_a_plaintext_cluster_when_probed_then_it_says_who_answered_and_what_it_has() {
    let broker = broker(FakeBrokerOptions::default());

    let found = runtime()
        .block_on(probe(options(broker.address(), None)))
        .expect("the probe succeeds");

    assert_eq!(found.reached, broker.address());
    assert_eq!((found.brokers, found.topics), (1, 2));
    assert_eq!(found.tls, None);
}

#[test]
fn given_a_tls_listener_when_probed_then_the_version_it_agreed_on_is_known() {
    let broker = broker(FakeBrokerOptions {
        tls: Some((ssl("server.crt"), ssl("server.key"))),
        ..FakeBrokerOptions::default()
    });
    let certs = TlsCertOptions {
        insecure: true,
        ..TlsCertOptions::default()
    };

    let found = runtime()
        .block_on(probe(options(broker.address(), Some(&certs))))
        .expect("the probe succeeds");

    assert_eq!(found.tls, Some("TLSv1.3"));
}

#[test]
fn given_two_brokers_and_a_wrong_password_when_probed_then_the_one_that_refused_is_named() {
    let login = Some(("app".to_owned(), "right".to_owned()));
    let first = broker(FakeBrokerOptions {
        plain_login: login.clone(),
        ..FakeBrokerOptions::default()
    });
    let second = broker(FakeBrokerOptions {
        plain_login: login,
        ..FakeBrokerOptions::default()
    });

    let failure = runtime()
        .block_on(probe(ConnectOptions {
            brokers: vec![first.address(), second.address()],
            tls: None,
            sasl: Some(Sasl {
                mechanism: SaslMechanism::Plain,
                username: "app".to_owned(),
                password: "wrong".to_owned(),
            }),
            timeout: TIMEOUT,
        }))
        .expect_err("the login is refused");

    assert!(failure.login_refused);
    let refused = [&first, &second].map(|broker| {
        format!(
            "the Kafka broker at {} refused the SASL login",
            broker.address()
        )
    });
    assert!(
        refused.contains(&failure.error.message),
        "{:?}",
        failure.error
    );
}

#[test]
fn given_nothing_listening_when_probed_then_it_is_not_the_login() {
    let closed = std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .expect("a free port")
        .to_string();

    let failure = runtime()
        .block_on(probe(ConnectOptions {
            timeout: SHORT_TIMEOUT,
            ..options(closed.clone(), None)
        }))
        .expect_err("nothing listens");

    assert!(!failure.login_refused);
    assert_eq!(
        failure.error.message,
        format!("could not connect to Kafka at {closed}")
    );
    assert_eq!(failure.error.exit_code, Exit::Transport);
}

#[test]
fn given_a_registry_with_a_login_in_its_url_when_asked_for_subjects_then_only_the_count_shows() {
    let registry = FakeRegistry::start(vec![
        ("orders-value".to_owned(), 1, "\"string\"".to_owned()),
        ("refunds-value".to_owned(), 2, "\"string\"".to_owned()),
    ])
    .expect("the fake registry starts");
    let url = registry.url().replace("http://", "http://key:hidden@");
    let certs = TlsCertOptions::default();
    let asked = Registry {
        url: &url,
        tls_certs: &certs,
        timeout_ms: 5_000,
    };

    let subjects = runtime().block_on(asked.subjects()).expect("an answer");

    assert_eq!(subjects, 2);
    assert_eq!(asked.shown().expect("a url"), registry.url());
    assert_eq!(registry.logins().len(), 1);
}
