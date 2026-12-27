//! `preman-websocket-fake [port] [cert.pem key.pem]`: the fake server on its own, to try the CLI
//! against by hand. With a certificate chain and a key it speaks TLS. It serves until it is stopped.

use preman_websocket_fake::{FakeWebSocket, FakeWebSocketOptions};

const DEFAULT_PORT: u16 = 8765;

fn main() -> std::io::Result<()> {
    let mut arguments = std::env::args().skip(1).peekable();
    let port = arguments.next_if(|argument| argument.parse::<u16>().is_ok());
    let tls = match (arguments.next(), arguments.next()) {
        (Some(cert), Some(key)) => Some((std::fs::read(cert)?, std::fs::read(key)?)),
        _ => None,
    };
    let server = FakeWebSocket::start(FakeWebSocketOptions {
        port: port
            .and_then(|port| port.parse().ok())
            .unwrap_or(DEFAULT_PORT),
        tls,
    })?;
    println!("fake WebSocket server on {}", server.url("/echo"));
    loop {
        std::thread::park();
    }
}
