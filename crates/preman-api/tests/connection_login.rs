//! A MySQL server that asks for a login method preman does not speak, as it does for a
//! `sha256_password` account and, some of the time, for a user that does not exist.

mod support;

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};

use preman_api::connections;
use preman_connection::ConnectionSpec;

const FIXTURE_SQL_WS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/sql-ws");
const DETAIL: &str = "Driver error: `Unknown authentication plugin `sha256_password'.'. MySQL asked for a login method preman does not support. It also does this for a user that does not exist, so check the user name.";
const PROTOCOL_VERSION: u8 = 10;
/// CONNECT_WITH_DB, PROTOCOL_41, SECURE_CONNECTION and PLUGIN_AUTH, low half first.
const CAPABILITIES: [[u8; 2]; 2] = [[0x08, 0x82], [0x08, 0x00]];
const CHARSET: u8 = 45;
const SALT: [u8; 20] = [b'x'; 20];
const SALT_START: usize = 8;
const AUTH_SWITCH: u8 = 0xfe;

fn packet(sequence: u8, payload: &[u8]) -> Vec<u8> {
    let length = u32::try_from(payload.len())
        .expect("a short packet")
        .to_le_bytes();
    [&length[..3], &[sequence], payload].concat()
}

fn greeting() -> Vec<u8> {
    let auth_length = u8::try_from(SALT.len() + 1).expect("a short salt");
    [
        &[PROTOCOL_VERSION][..],
        b"8.4.0\0",
        &1_u32.to_le_bytes(),
        &SALT[..SALT_START],
        &[0],
        &CAPABILITIES[0],
        &[CHARSET, 2, 0],
        &CAPABILITIES[1],
        &[auth_length],
        &[0; 10],
        &SALT[SALT_START..],
        &[0],
        b"caching_sha2_password\0",
    ]
    .concat()
}

fn ask_for_sha256(mut client: TcpStream) -> std::io::Result<()> {
    client.write_all(&packet(0, &greeting()))?;
    let mut header = [0; 4];
    client.read_exact(&mut header)?;
    let length = u32::from_le_bytes([header[0], header[1], header[2], 0]);
    let mut login = vec![0; length as usize];
    client.read_exact(&mut login)?;
    let switch = [&[AUTH_SWITCH][..], b"sha256_password\0", &SALT, &[0]].concat();
    client.write_all(&packet(header[3] + 1, &switch))?;
    client.read_to_end(&mut Vec::new()).map(drop)
}

#[test]
fn given_an_unsupported_login_method_when_tested_then_the_user_is_suspected_and_not_the_host() {
    let server = TcpListener::bind("127.0.0.1:0").expect("a port");
    let port = server.local_addr().expect("an address").port();
    std::thread::spawn(move || {
        for client in server.incoming().flatten() {
            let _ = ask_for_sha256(client);
        }
    });
    let clone = support::clone_of(FIXTURE_SQL_WS);
    std::fs::write(
        format!("{}/postman/environments/Q.environment.yaml", clone.root),
        "name: Q\nvalues:\n  - key: host\n    value: 127.0.0.1\n",
    )
    .expect("the environment");
    let spec = ConnectionSpec::sql(format!("mysql://nobody:pw@{{{{host}}}}:{port}/shop"));
    let answer = connections::test(&clone.root, &spec, Some("Q"), None).expect("a test");

    assert!(!answer.ok);
    assert_eq!(answer.field, None);
    assert!(answer.variable.is_none());
    let message = answer.message.expect("a message");
    assert!(
        message.starts_with("could not connect to MySQL at"),
        "{message}"
    );
    assert_eq!(answer.detail.as_deref(), Some(DETAIL));
}
