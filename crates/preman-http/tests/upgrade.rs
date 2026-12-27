//! `upgrade()`: an exchange that ends in another protocol on the same connection, and the urls of a
//! WebSocket, which starts as one.

use std::sync::{Arc, Mutex};

use preman_errors::PremanError;
use preman_http::body::BodyBytes;
use preman_http::headers::KeyValue;
use preman_http::invoke::{HttpInvokeOptions, HttpInvokeResult, Upgraded, upgrade};
use preman_http::request::{BuildHttpRequestOptions, build_http_request};
use preman_http::target::{ResolveHttpUrlOptions, ResolvedHttpUrl, Schemes, resolve_http_url};
use preman_tls::certs::{TlsCertOptions, empty_tls_certs};
use preman_vars::interpolate::NoGenerators;
use preman_vars::store::{Scope, VariableStore};
use preman_workspace::files::{ResolvedAuth, ScriptOrigin};
use preman_yaml::parse::{Mode, parse};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const HEAD_END: &str = "\r\n\r\n";
const SWITCHING: &str =
    "HTTP/1.1 101 Switching Protocols\r\nUpgrade: test\r\nConnection: Upgrade\r\n\r\n";

/// Answers the n-th connection with the n-th reply, then echoes what comes after the head.
struct Server {
    port: u16,
    heads: Arc<Mutex<Vec<String>>>,
}

impl Server {
    async fn start(replies: impl FnOnce(u16) -> Vec<String>) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("address").port();
        let replies = replies(port);
        let heads = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&heads);
        tokio::spawn(async move {
            for reply in replies {
                let (socket, _) = listener.accept().await.expect("accept");
                tokio::spawn(answer(socket, reply, Arc::clone(&seen)));
            }
        });
        Server { port, heads }
    }

    fn head(&self, n: usize) -> String {
        self.heads.lock().expect("heads")[n].clone()
    }
}

async fn answer(mut socket: TcpStream, reply: String, heads: Arc<Mutex<Vec<String>>>) {
    let mut head = Vec::new();
    while !head.ends_with(HEAD_END.as_bytes()) {
        head.push(socket.read_u8().await.expect("the whole head"));
    }
    heads
        .lock()
        .expect("heads")
        .push(String::from_utf8(head).expect("text"));
    socket.write_all(reply.as_bytes()).await.expect("reply");
    let (mut read, mut write) = socket.split();
    let _ = tokio::io::copy(&mut read, &mut write).await;
}

fn header(key: &str, value: &str) -> KeyValue {
    KeyValue {
        key: key.to_owned(),
        value: value.to_owned(),
        disabled: None,
    }
}

fn options<'a>(url: &str, tls: &'a TlsCertOptions) -> HttpInvokeOptions<'a> {
    HttpInvokeOptions {
        url: url::Url::parse(url).expect("url"),
        method: "GET".to_owned(),
        headers: vec![
            header("Upgrade", "test"),
            header("Authorization", "Bearer t-1"),
        ],
        body: None,
        timeout_ms: 5000,
        jar: None,
        max_redirects: None,
        tls_certs: tls,
        signal: None,
        stream: None,
        pool: None,
    }
}

async fn ask(url: &str) -> (HttpInvokeResult, Option<Upgraded>) {
    upgrade(options(url, &empty_tls_certs())).await
}

#[tokio::test]
async fn given_a_frame_in_the_same_packet_as_the_101_when_read_then_it_is_not_lost() {
    let server = Server::start(|_| vec![format!("{SWITCHING}first bytes")]).await;

    let (result, upgraded) = ask(&format!("ws://127.0.0.1:{}/feed?a=1", server.port)).await;

    let mut upgraded = upgraded.expect("upgraded");
    // The server sent both in one write; whatever of it did not come with the head is still to read.
    let mut first = std::mem::take(&mut upgraded.leftover);
    while first.len() < "first bytes".len() {
        first.push(upgraded.io.read_u8().await.expect("the rest"));
    }
    assert_eq!(first, b"first bytes");
    assert_eq!((result.status_code, result.body.as_str()), (101, ""));
    assert!(server.head(0).starts_with("GET /feed?a=1 HTTP/1.1\r\n"));

    upgraded.io.write_all(b"ping").await.expect("write");
    let mut echo = [0; 4];
    upgraded.io.read_exact(&mut echo).await.expect("read");
    assert_eq!(&echo, b"ping");
}

#[tokio::test]
async fn given_a_refusal_when_upgrading_then_the_whole_answer_is_kept_and_no_connection() {
    let refusal = "HTTP/1.1 401 Unauthorized\r\nContent-Length: 9\r\n\r\nno token!";
    let server = Server::start(|_| vec![refusal.to_owned()]).await;

    let (result, upgraded) = ask(&format!("ws://127.0.0.1:{}/", server.port)).await;

    assert!(upgraded.is_none());
    assert_eq!(
        (result.status_code, result.body.as_str()),
        (401, "no token!")
    );
    assert_eq!(result.message, "");
}

#[tokio::test]
async fn given_a_redirect_to_http_on_the_same_host_when_upgrading_then_it_is_ws_and_keeps_the_login()
 {
    let server = Server::start(|port| {
        vec![
            format!(
                "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{port}/new\r\nContent-Length: 0\r\n\r\n"
            ),
            SWITCHING.to_owned(),
        ]
    })
    .await;

    let (result, upgraded) = ask(&format!("ws://127.0.0.1:{}/old", server.port)).await;

    assert!(upgraded.is_some());
    assert_eq!(
        result.final_url,
        format!("ws://127.0.0.1:{}/new", server.port)
    );
    assert!(server.head(1).contains("Authorization: Bearer t-1\r\n"));
}

#[tokio::test]
async fn given_a_redirect_to_another_host_when_upgrading_then_the_login_stays_behind() {
    let server = Server::start(|port| {
        vec![
            format!(
                "HTTP/1.1 302 Found\r\nLocation: ws://localhost:{port}/new\r\nContent-Length: 0\r\n\r\n"
            ),
            SWITCHING.to_owned(),
        ]
    })
    .await;

    let (_, upgraded) = ask(&format!("ws://127.0.0.1:{}/old", server.port)).await;

    assert!(upgraded.is_some());
    assert!(server.head(1).contains("Upgrade: test\r\n"));
    assert!(!server.head(1).contains("Authorization"));
}

#[tokio::test]
async fn given_a_redirect_to_another_protocol_when_upgrading_then_it_is_not_followed() {
    let server = Server::start(|_| {
        vec!["HTTP/1.1 302 Found\r\nLocation: ftp://127.0.0.1/\r\nContent-Length: 0\r\n\r\n".into()]
    })
    .await;

    let (result, upgraded) = ask(&format!("ws://127.0.0.1:{}/", server.port)).await;

    assert!(upgraded.is_none());
    assert_eq!(result.message, "Invalid URL");
}

#[tokio::test]
async fn given_a_method_and_a_body_when_upgrading_then_a_bare_get_is_sent() {
    let server = Server::start(|_| vec![SWITCHING.to_owned()]).await;
    let tls = empty_tls_certs();

    let (_, upgraded) = upgrade(HttpInvokeOptions {
        method: "POST".to_owned(),
        body: Some(BodyBytes::Text("hello".to_owned())),
        ..options(&format!("ws://127.0.0.1:{}/", server.port), &tls)
    })
    .await;

    assert!(upgraded.expect("upgraded").leftover.is_empty());
    assert!(server.head(0).starts_with("GET / HTTP/1.1\r\n"));
    assert!(!server.head(0).to_lowercase().contains("content-length"));
}

fn resolve(
    raw: &str,
    over: Option<&str>,
    tls: Option<bool>,
) -> Result<ResolvedHttpUrl, PremanError> {
    resolve_http_url(&ResolveHttpUrlOptions {
        raw_url: raw.to_owned(),
        override_url: over.map(str::to_owned),
        tls_override: tls,
        schemes: Schemes::WebSocket,
    })
}

#[test]
fn given_a_websocket_url_when_resolved_then_http_schemes_stand_for_its_own() {
    for (raw, over, tls, want) in [
        ("host:81/x", None, None, "ws://host:81/x"),
        ("ws://host/x", None, None, "ws://host/x"),
        ("http://host/x", None, None, "ws://host/x"),
        ("https://host/x", None, None, "wss://host/x"),
        ("wss://host/x", None, Some(false), "ws://host/x"),
        ("host/x", None, Some(true), "wss://host/x"),
        (
            "{{base}}/x?a=1",
            Some("https://other"),
            None,
            "wss://other/x?a=1",
        ),
    ] {
        let resolved = resolve(raw, over, tls).unwrap_or_else(|e| panic!("{raw}: {}", e.message));
        assert_eq!(resolved.url.as_str(), want, "{raw}");
        assert_eq!(resolved.target.tls, want.starts_with("wss:"), "{raw}");
        assert!(want.starts_with(&resolved.target.origin), "{raw}");
    }
}

#[test]
fn given_no_host_or_another_scheme_when_resolved_as_a_websocket_then_the_error_says_what_is_taken()
{
    let missing = resolve("/feed", None, None).expect_err("no host");
    assert_eq!(
        missing.message,
        "could not determine a WebSocket server from \"/feed\""
    );
    let other = resolve("ftp://host/x", None, None).expect_err("ftp");
    assert_eq!(
        other.message,
        "request url \"ftp://host/x\" uses an unsupported scheme ftp:"
    );
    assert_eq!(
        other.details,
        ["only ws, wss, http and https are supported"]
    );
}

#[test]
fn given_a_websocket_request_when_built_then_its_params_and_login_are_the_handshakes() {
    let request = parse(
        "$kind: websocket-request\nurl: \"{{host}}/feed\"\nqueryParams:\n  - {key: channel, value: a&b}\n  - {value: nameless}\n  - {key: null, value: nameless}\nheaders:\n  Sec-WebSocket-Protocol: v2\n",
        Mode::Strict,
    )
    .expect("yaml");
    let auth = ResolvedAuth {
        auth: parse(
            "type: bearer\ncredentials:\n  token: \"{{token}}\"\n",
            Mode::Strict,
        )
        .expect("yaml"),
        origin: ScriptOrigin::request(),
    };
    let store = VariableStore::new().with_scope(
        Scope::Environment,
        [("host", "127.0.0.1:81"), ("token", "t-1")],
    );

    let built = build_http_request(BuildHttpRequestOptions {
        request: &request,
        auth: Some(&auth),
        store: &store,
        url_override: None,
        tls_override: Some(true),
        schemes: Schemes::WebSocket,
        files: None,
        boundary: None,
        dynamic: &mut NoGenerators,
    })
    .expect("built");

    assert_eq!(built.url.as_str(), "wss://127.0.0.1:81/feed?channel=a%26b");
    assert!(built.target.tls);
    assert_eq!(
        built.headers,
        [
            header("Sec-WebSocket-Protocol", "v2"),
            header("Authorization", "Bearer t-1")
        ]
    );
}
