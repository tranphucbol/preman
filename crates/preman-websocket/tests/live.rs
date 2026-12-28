//! Checks against a server preman did not write, ignored by default (record 152). It must echo each
//! message. The url comes from the environment and the test is skipped when it is unset:
//!
//! ```text
//! PREMAN_WEBSOCKET_URL=ws://127.0.0.1:8080
//! cargo test -p preman-websocket --test live -- --ignored
//! ```

use std::time::Duration;

use preman_http::invoke::HttpInvokeOptions;
use preman_tls::certs::empty_tls_certs;
use preman_websocket::content::Payload;
use preman_websocket::handshake::{Outcome, connect};
use preman_websocket::session::{EndedBy, Event, Limits, NORMAL, Session};

const URL: &str = "PREMAN_WEBSOCKET_URL";
const PATIENCE: Duration = Duration::from_secs(20);
const PAYLOAD: usize = 4 * 1024 * 1024;
/// More than one frame of most servers, and past what a socket buffer holds.
const LARGE: usize = 1024 * 1024;

#[tokio::test]
#[ignore = "needs an echo server: see the module"]
async fn given_a_live_echo_server_when_text_and_bytes_are_sent_then_the_same_come_back() {
    let Ok(url) = std::env::var(URL) else { return };
    let tls = empty_tls_certs();
    let handshake = connect(HttpInvokeOptions {
        url: url::Url::parse(&url).expect("url"),
        method: String::new(),
        headers: Vec::new(),
        body: None,
        timeout_ms: PATIENCE.as_millis() as u64,
        jar: None,
        max_redirects: None,
        tls_certs: &tls,
        signal: None,
        stream: None,
        pool: None,
    })
    .await;
    let Outcome::Open { connection, .. } = handshake.outcome else {
        panic!("not open: {:?}", handshake.response);
    };
    let messages = [
        Payload::Text("{\"subscribe\": \"đơn hàng\"}".to_owned()),
        Payload::Binary(vec![0, 1, 255]),
        Payload::Text("x".repeat(LARGE)),
    ];
    let limits = Limits {
        messages: Some(messages.len()),
        idle: None,
        total: Some(PATIENCE),
        payload: PAYLOAD,
        outgoing: LARGE,
    };
    let mut session = Session::open(connection, limits, None).await;
    for message in messages.clone() {
        session.send(message).expect("it fits");
    }

    let mut received = Vec::new();
    let end = loop {
        match session.next().await.expect("an end") {
            Event::Received(payload) => received.push(payload),
            Event::Sent => {}
            Event::Ended(end) => break end,
        }
    };

    assert_eq!(received, messages);
    assert_eq!((end.by, end.code), (EndedBy::Messages, NORMAL));
}
