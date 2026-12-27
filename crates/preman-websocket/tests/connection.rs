//! The handshake and the session against the fake server, over ws and wss.

use std::time::Duration;

use preman_http::headers::KeyValue;
use preman_http::invoke::{AbortSignal, HttpInvokeOptions, Upgraded};
use preman_tls::certs::{TlsCertOptions, empty_tls_certs};
use preman_websocket::content::Payload;
use preman_websocket::handshake::{Handshake, Outcome, connect};
use preman_websocket::session::{End, EndedBy, Event, Limits, Session};
use preman_websocket_fake::{FakeWebSocket, FakeWebSocketOptions, Left, Received};

const SSL: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/ssl");
/// Long enough for a busy machine, and only waited for when something is wrong.
const PATIENCE: Duration = Duration::from_secs(20);
const MEGABYTE: usize = 1024 * 1024;
const LIMITS: Limits = Limits {
    messages: None,
    idle: None,
    total: Some(PATIENCE),
    payload: MEGABYTE,
    outgoing: MEGABYTE,
};

fn serve() -> FakeWebSocket {
    FakeWebSocket::start(FakeWebSocketOptions::default()).expect("the fake starts")
}

fn serve_tls() -> FakeWebSocket {
    let read = |name: &str| std::fs::read(format!("{SSL}/{name}")).expect(name);
    FakeWebSocket::start(FakeWebSocketOptions {
        tls: Some((read("server.crt"), read("server.key"))),
        port: 0,
    })
    .expect("the fake starts")
}

fn our_ca() -> TlsCertOptions {
    TlsCertOptions {
        extra_ca_certs: Some(std::fs::read(format!("{SSL}/ca.crt")).expect("ca.crt")),
        ..empty_tls_certs()
    }
}

async fn shake(url: &str, headers: &[(&str, &str)], tls: &TlsCertOptions) -> Handshake {
    connect(HttpInvokeOptions {
        url: url::Url::parse(url).expect("url"),
        method: String::new(),
        headers: headers
            .iter()
            .map(|(key, value)| KeyValue {
                key: (*key).to_owned(),
                value: (*value).to_owned(),
                disabled: None,
            })
            .collect(),
        body: None,
        timeout_ms: PATIENCE.as_millis() as u64,
        jar: None,
        max_redirects: None,
        tls_certs: tls,
        signal: None,
        stream: None,
        pool: None,
    })
    .await
}

fn opened(handshake: Handshake) -> (Upgraded, Option<String>) {
    match handshake.outcome {
        Outcome::Open {
            connection,
            protocol,
        } => (connection, protocol),
        Outcome::Refused(why) | Outcome::Failed(why) => panic!("not open: {why}"),
    }
}

fn refused(handshake: &Handshake) -> &str {
    match &handshake.outcome {
        Outcome::Refused(why) => why,
        Outcome::Failed(why) => panic!("failed: {why}"),
        Outcome::Open { .. } => panic!("it opened"),
    }
}

fn text(text: &str) -> Payload {
    Payload::Text(text.to_owned())
}

/// Opens `path`, sends `messages` and gives everything that happened until the end.
async fn talk(
    server: &FakeWebSocket,
    path: &str,
    messages: Vec<Payload>,
    limits: Limits,
) -> (Vec<Event>, End) {
    let (connection, _) = opened(shake(&server.url(path), &[], &our_ca()).await);
    let mut session = Session::open(connection, limits, None).await;
    for message in messages {
        session.send(message).expect("it fits");
    }
    finish(&mut session).await
}

async fn finish(session: &mut Session) -> (Vec<Event>, End) {
    let mut events = Vec::new();
    while let Some(event) = session.next().await {
        if let Event::Ended(end) = event {
            assert_eq!(session.next().await, None);
            return (events, end);
        }
        events.push(event);
    }
    panic!("no end after {events:?}");
}

fn end(by: EndedBy, code: u16, reason: &str) -> End {
    End {
        by,
        code,
        reason: reason.to_owned(),
        fault: None,
    }
}

fn after(messages: usize) -> Limits {
    Limits {
        messages: Some(messages),
        ..LIMITS
    }
}

#[tokio::test]
async fn given_ws_and_wss_when_messages_are_echoed_then_they_come_back_as_they_were() {
    for server in [serve(), serve_tls()] {
        let sent = vec![text("héllo"), Payload::Binary(vec![0, 255]), text("")];

        let (events, ended) = talk(&server, "/echo", sent.clone(), after(3)).await;

        let received: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                Event::Received(payload) => Some(payload.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(received, sent);
        assert_eq!(events.len(), 6, "{events:?}");
        assert_eq!(ended, end(EndedBy::Messages, 1000, ""));
        assert_eq!(
            server.received(),
            [
                Received::Text("héllo".to_owned()),
                Received::Binary(vec![0, 255]),
                Received::Text(String::new()),
            ]
        );
        assert_eq!(
            server.left(1, PATIENCE),
            [Left::Closed(Some(1000), String::new())]
        );
    }
}

#[tokio::test]
async fn given_an_unknown_certificate_when_connecting_then_the_handshake_fails_with_a_hint() {
    let server = serve_tls();

    let handshake = shake(&server.url("/echo"), &[], &empty_tls_certs()).await;

    let Outcome::Failed(why) = &handshake.outcome else {
        panic!("the certificate was trusted");
    };
    assert!(why.contains("certificate"), "{why}");
    assert!(!handshake.response.warnings.is_empty());
    assert_eq!(server.heads(), Vec::<String>::new());
}

#[tokio::test]
async fn given_nobody_listening_when_connecting_then_the_handshake_fails() {
    let url = serve().url("/echo");

    let handshake = shake(&url, &[], &empty_tls_certs()).await;

    assert!(matches!(&handshake.outcome, Outcome::Failed(why) if why.contains("ECONNREFUSED")));
}

#[tokio::test]
async fn given_authored_handshake_headers_when_connecting_then_preman_sends_its_own_and_says_so() {
    let server = serve();
    let authored = [
        ("upgrade", "h2c"),
        ("Sec-WebSocket-Key", "mine"),
        ("Sec-WebSocket-Version", "8"),
        ("Sec-WebSocket-Extensions", "permessage-deflate"),
        ("Authorization", "Bearer t-1"),
    ];

    let handshake = shake(&server.url("/echo?room=1"), &authored, &empty_tls_certs()).await;

    let warnings = &handshake.response.warnings;
    assert_eq!(warnings.len(), 4, "{warnings:?}");
    assert!(warnings[0].starts_with("header upgrade is not sent"));
    let head = server.heads().remove(0);
    assert!(head.starts_with("GET /echo?room=1 HTTP/1.1\r\n"), "{head}");
    for line in [
        "Upgrade: websocket",
        "Connection: Upgrade",
        "Sec-WebSocket-Version: 13",
        "Authorization: Bearer t-1",
    ] {
        assert_eq!(
            head.lines().filter(|sent| *sent == line).count(),
            1,
            "{head}"
        );
    }
    assert!(
        !head.contains("mine") && !head.contains("deflate"),
        "{head}"
    );
    opened(handshake);
}

#[tokio::test]
async fn given_a_wrong_accept_key_when_connecting_then_the_handshake_is_refused() {
    let handshake = shake(&serve().url("/bad-accept"), &[], &empty_tls_certs()).await;

    assert!(refused(&handshake).contains("Sec-WebSocket-Accept"));
    assert_eq!(handshake.response.status_code, 101);
}

#[tokio::test]
async fn given_an_extension_nobody_offered_when_connecting_then_the_handshake_is_refused() {
    let handshake = shake(&serve().url("/extension"), &[], &empty_tls_certs()).await;

    assert!(refused(&handshake).contains("\"permessage-deflate\""));
}

#[tokio::test]
async fn given_a_protocol_nobody_offered_when_connecting_then_the_handshake_fails() {
    let server = serve();
    let offer = [("Sec-WebSocket-Protocol", "chat.v1, chat.v2")];

    let other = shake(&server.url("/protocol/soap"), &offer, &empty_tls_certs()).await;
    let unasked = shake(&server.url("/protocol/soap"), &[], &empty_tls_certs()).await;

    for handshake in [other, unasked] {
        assert!(refused(&handshake).contains("\"soap\", which was not offered"));
    }
}

#[tokio::test]
async fn given_offered_protocols_when_connecting_then_the_picked_one_is_known_and_none_is_a_warning()
 {
    let server = serve();
    let offer = [("Sec-WebSocket-Protocol", "chat.v1, chat.v2")];

    let picked = shake(&server.url("/echo"), &offer, &empty_tls_certs()).await;
    assert_eq!(picked.response.warnings, Vec::<String>::new());
    assert_eq!(opened(picked).1.as_deref(), Some("chat.v1"));

    let none = shake(&server.url("/no-protocol"), &offer, &empty_tls_certs()).await;
    assert_eq!(
        none.response.warnings,
        ["the server picked none of the offered protocols: chat.v1, chat.v2"]
    );
    assert_eq!(opened(none).1, None);
}

#[tokio::test]
async fn given_a_401_when_connecting_then_it_is_refused_with_the_answer_kept() {
    let handshake = shake(&serve().url("/refuse/401"), &[], &empty_tls_certs()).await;

    assert_eq!(
        refused(&handshake),
        "the server answered 401 Refused instead of 101"
    );
    assert_eq!(handshake.response.body, "no token");
}

#[tokio::test]
async fn given_a_redirect_when_connecting_then_the_session_is_on_the_second_url() {
    let server = serve();

    let handshake = shake(&server.url("/redirect/push/1"), &[], &empty_tls_certs()).await;

    assert_eq!(handshake.response.final_url, server.url("/push/1"));
    let mut session = Session::open(opened(handshake).0, after(1), None).await;
    let (events, _) = finish(&mut session).await;
    assert_eq!(events, [Event::Received(text("message 1"))]);
}

#[tokio::test]
async fn given_messages_in_the_packet_of_the_101_when_read_then_none_is_lost() {
    let (events, ended) = talk(&serve(), "/push/5", Vec::new(), after(5)).await;

    let expected: Vec<_> = (1..=5)
        .map(|n| Event::Received(text(&format!("message {n}"))))
        .collect();
    assert_eq!(events, expected);
    assert_eq!(ended.by, EndedBy::Messages);
}

#[tokio::test]
async fn given_a_server_that_talks_first_when_the_message_limit_is_reached_then_ours_is_still_sent()
{
    let server = serve();

    let (events, _) = talk(&server, "/push/3", vec![text("hi")], after(1)).await;

    assert!(events.contains(&Event::Sent), "{events:?}");
    assert_eq!(events.len(), 2, "{events:?}");
    server.left(1, PATIENCE);
    assert_eq!(server.received(), [Received::Text("hi".to_owned())]);
}

#[tokio::test]
async fn given_a_server_that_closes_when_read_then_its_code_and_reason_are_the_end() {
    let server = serve();
    for (path, code, reason) in [
        ("/close/1000", 1000, ""),
        ("/close/4001/bye", 4001, "bye"),
        ("/close", 1005, ""),
        // tungstenite takes neither and says 1002 "Protocol violation" for both.
        ("/close/1014/bad-gateway", 1014, "bad-gateway"),
        ("/close/5000/ours", 5000, "ours"),
    ] {
        let (events, ended) = talk(&server, path, Vec::new(), LIMITS).await;

        assert_eq!(events, []);
        assert_eq!(ended, end(EndedBy::Server, code, reason), "{path}");
    }
    assert_eq!(
        server.left(3, PATIENCE)[..3],
        [
            Left::Closed(Some(1000), String::new()),
            Left::Closed(Some(4001), "bye".to_owned()),
            Left::Closed(None, String::new()),
        ]
    );
}

#[tokio::test]
async fn given_a_connection_that_drops_when_read_then_the_code_is_1006() {
    for server in [serve(), serve_tls()] {
        let (_, ended) = talk(&server, "/drop", Vec::new(), LIMITS).await;

        assert_eq!((ended.by, ended.code), (EndedBy::Server, 1006));
        assert!(
            ended
                .fault
                .is_some_and(|fault| fault.contains("without a close frame"))
        );
    }
}

#[tokio::test]
async fn given_a_ping_when_reading_then_it_is_answered_and_not_a_message() {
    let (events, _) = talk(&serve(), "/ping", Vec::new(), after(1)).await;

    assert_eq!(events, [Event::Received(text("pong"))]);
}

#[tokio::test]
async fn given_a_message_in_pieces_with_a_ping_between_when_read_then_it_is_one_message() {
    let (events, _) = talk(&serve(), "/fragments", Vec::new(), after(2)).await;

    assert_eq!(
        events,
        [
            Event::Received(text("one whole message")),
            Event::Received(text("pong")),
        ]
    );
}

#[tokio::test]
async fn given_a_message_over_the_limit_when_read_then_preman_closes_with_1009() {
    for server in [serve(), serve_tls()] {
        let limits = Limits {
            payload: 1000,
            ..LIMITS
        };

        let (exact, _) = talk(
            &server,
            "/huge/1000",
            Vec::new(),
            Limits {
                messages: Some(1),
                ..limits
            },
        )
        .await;
        // Far more than the socket buffers hold, so the server only reads the close if preman reads on.
        let (events, ended) = talk(&server, "/huge/8000000", Vec::new(), limits).await;

        assert_eq!(exact.len(), 1);
        assert_eq!(events, []);
        assert_eq!((ended.by, ended.code), (EndedBy::Fault, 1009));
        assert_eq!(
            ended.fault.as_deref(),
            Some("the server sent a message of 8000000 bytes; the limit is 1000")
        );
        assert_eq!(
            server.left(2, PATIENCE)[1],
            Left::Closed(Some(1009), String::new())
        );
    }
}

#[tokio::test]
async fn given_bad_utf8_or_a_broken_frame_when_read_then_preman_closes_with_the_code_for_it() {
    let server = serve();
    for (path, code, why) in [
        ("/bad-utf8", 1007, "not UTF-8"),
        ("/broken", 1002, "broke the WebSocket protocol"),
    ] {
        let (_, ended) = talk(&server, path, Vec::new(), LIMITS).await;

        assert_eq!((ended.by, ended.code), (EndedBy::Fault, code));
        assert!(ended.fault.is_some_and(|fault| fault.contains(why)));
    }
    assert_eq!(
        server.left(2, PATIENCE),
        [
            Left::Closed(Some(1007), String::new()),
            Left::Closed(Some(1002), String::new()),
        ]
    );
}

#[tokio::test]
async fn given_many_large_messages_when_echoed_then_neither_side_waits_for_the_other() {
    const COUNT: usize = 24;
    let large = text(&"x".repeat(MEGABYTE));

    let (events, ended) = talk(&serve(), "/echo", vec![large; COUNT], after(COUNT)).await;

    let sent = events.iter().filter(|event| **event == Event::Sent).count();
    assert_eq!((sent, events.len()), (COUNT, COUNT * 2));
    assert_eq!(ended.by, EndedBy::Messages);
}

#[tokio::test]
async fn given_a_cancel_when_waiting_then_the_session_closes_and_says_cancelled() {
    let server = serve();
    let (connection, _) = opened(shake(&server.url("/silent"), &[], &empty_tls_certs()).await);
    let signal = AbortSignal::new();
    let mut session = Session::open(connection, LIMITS, Some(signal.clone())).await;

    let ((events, ended), ()) = tokio::join!(finish(&mut session), async { signal.abort() });

    assert_eq!(events, []);
    assert_eq!(ended, end(EndedBy::Cancelled, 1000, ""));
    assert_eq!(
        server.left(1, PATIENCE),
        [Left::Closed(Some(1000), String::new())]
    );
}

#[tokio::test]
async fn given_large_echoes_when_the_message_limit_is_reached_early_then_the_rest_is_still_sent() {
    const COUNT: usize = 24;
    let server = serve();
    let large = text(&"x".repeat(MEGABYTE));

    let (events, ended) = talk(&server, "/echo", vec![large; COUNT], after(1)).await;

    let received = events
        .iter()
        .filter(|event| matches!(event, Event::Received(_)))
        .count();
    assert_eq!((received, events.len()), (1, COUNT + 1));
    assert_eq!(ended, end(EndedBy::Messages, 1000, ""));
    server.left(1, PATIENCE);
    assert_eq!(server.received().len(), COUNT);
}
