//! Test support: just enough of a MySQL server, in the test process, to see what becomes of a
//! transaction (record 149).
//!
//! It holds tables as names with a row count, and no SQL parser: it knows `CREATE TABLE`,
//! `DROP TABLE`, `TRUNCATE`, `INSERT INTO`, `SHOW TABLES`, and `CALL drop_<table>()`, a procedure
//! that drops the table, `CALL stall_<table>()`, one that drops it and does not end, or
//! `CALL fail_<table>()`, one that drops it and then fails. As on a real server, `CREATE`, `DROP`,
//! `TRUNCATE` and the three procedures commit the open transaction by
//! themselves, and a rollback undoes an `INSERT`. Any other statement is answered with an OK.
//! What the real servers do is measured in `crates/preman-sql/tests/live.rs`.

use std::collections::BTreeMap;
use std::io::{self, Read as _, Write as _};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

const COM_QUIT: u8 = 1;
const COM_QUERY: u8 = 3;
/// Long passwords, the 4.1 protocol, transactions, secure connections; then plugin logins.
const CAPABILITIES: ([u8; 2], [u8; 2]) = ([0x01, 0xa2], [0x08, 0]);
const UTF8MB4: u8 = 45;
const SALT: &[u8; 20] = b"saltsaltsaltsaltsalt";
const LOGIN: &[u8] = b"mysql_native_password\0";
const IN_TRANSACTION: u8 = 1;
const AUTOCOMMIT: u8 = 2;
const VAR_STRING: u8 = 0xfd;
const UNKNOWN_TABLE: (u16, &str) = (1051, "42S02");
const NO_SAVEPOINT: (u16, &str) = (1305, "42000");
/// What the driver and preman ask a server about itself.
const PACKET_LIMIT: &str = "67108864";
const WAIT_SECONDS: &str = "28800";
const DROPPING_PROCEDURE: &str = "drop_";
const STALLING_PROCEDURE: &str = "stall_";
const FAILING_PROCEDURE: &str = "fail_";
/// Longer than any client of the tests waits.
const STALL: Duration = Duration::from_secs(60);

type Tables = BTreeMap<String, u64>;

#[derive(Default)]
struct Shared {
    tables: Tables,
    statements: Vec<String>,
}

/// A running server. It lives as long as the process: a test ends with it.
pub struct FakeMysql {
    address: SocketAddr,
    shared: Arc<Mutex<Shared>>,
}

impl FakeMysql {
    /// Listens on `port` of 127.0.0.1, or any free one for 0, and answers as the server of this
    /// `VERSION()`: `8.4.13`, or `8.0.11-TiDB-v8.5.1`.
    pub fn start(port: u16, version: &str, tables: &[&str]) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
        let address = listener.local_addr()?;
        let shared = Arc::new(Mutex::new(Shared {
            tables: tables.iter().map(|name| ((*name).to_owned(), 0)).collect(),
            statements: Vec::new(),
        }));
        let (state, version) = (Arc::clone(&shared), version.to_owned());
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (shared, version) = (Arc::clone(&state), version.clone());
                std::thread::spawn(move || {
                    let mut session = Session {
                        stream,
                        sequence: 0,
                        version,
                        shared,
                        transaction: None,
                        savepoint: false,
                    };
                    // A client that goes away ends its session, and an open transaction with it.
                    let _ = session.serve();
                    session.roll_back();
                });
            }
        });
        Ok(Self { address, shared })
    }

    pub fn url(&self) -> String {
        format!("mysql://root@{}/shop", self.address)
    }

    /// The tables there are, each with its row count.
    pub fn tables(&self) -> Tables {
        lock(&self.shared).tables.clone()
    }

    /// Every text the clients sent, preman's own statements among them.
    pub fn statements(&self) -> Vec<String> {
        lock(&self.shared).statements.clone()
    }
}

fn lock(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

enum Answer {
    Ok {
        affected: u8,
    },
    Rows {
        names: Vec<String>,
        rows: Vec<Vec<String>>,
    },
    Error((u16, &'static str), String),
}

const DONE: Answer = Answer::Ok { affected: 0 };

struct Session {
    stream: TcpStream,
    sequence: u8,
    version: String,
    shared: Arc<Mutex<Shared>>,
    /// The tables as the open transaction found them.
    transaction: Option<Tables>,
    savepoint: bool,
}

impl Session {
    fn serve(&mut self) -> io::Result<()> {
        let greeting = [
            b"\x0a",
            self.version.as_bytes(),
            b"\0\x01\0\0\0",
            &SALT[..8],
            &[0],
            &CAPABILITIES.0,
            &[UTF8MB4, AUTOCOMMIT, 0],
            &CAPABILITIES.1,
            &[21],
            &[0; 10],
            &SALT[8..],
            &[0],
            LOGIN,
        ]
        .concat();
        self.put(&greeting)?;
        self.take()?;
        self.answer(DONE)?;
        loop {
            let command = self.take()?;
            match command.split_first() {
                Some((&COM_QUIT, _)) | None => return Ok(()),
                Some((&COM_QUERY, text)) => {
                    let text = String::from_utf8_lossy(text).into_owned();
                    lock(&self.shared).statements.push(text.clone());
                    // One answer for all of them: the client takes the last one's.
                    let mut answer = DONE;
                    for sql in text.split("; ") {
                        answer = self.run(sql.trim().trim_end_matches(';'));
                    }
                    self.answer(answer)?;
                }
                Some(_) => self.answer(DONE)?,
            }
        }
    }

    fn run(&mut self, sql: &str) -> Answer {
        let words = sql.split_whitespace().collect::<Vec<_>>();
        let verb = |at: usize| {
            words
                .get(at)
                .map_or(String::new(), |word| word.to_uppercase())
        };
        let name = |at: usize| {
            let word = words.get(at).copied().unwrap_or_default();
            word.trim_matches(|c: char| !c.is_alphanumeric()).to_owned()
        };
        match (verb(0).as_str(), verb(1).as_str()) {
            ("START", _) => {
                self.commit();
                self.transaction = Some(lock(&self.shared).tables.clone());
                DONE
            }
            ("COMMIT", _) => self.commit(),
            ("ROLLBACK", _) => self.roll_back(),
            ("SAVEPOINT", _) => {
                self.savepoint = self.transaction.is_some();
                DONE
            }
            ("RELEASE", _) if self.savepoint => {
                self.savepoint = false;
                DONE
            }
            ("RELEASE", _) => Answer::Error(NO_SAVEPOINT, "SAVEPOINT does not exist".to_owned()),
            ("CREATE", "TABLE") => {
                self.commit();
                lock(&self.shared).tables.insert(name(2), 0);
                DONE
            }
            ("TRUNCATE", _) => {
                self.commit();
                lock(&self.shared).tables.insert(name(words.len() - 1), 0);
                DONE
            }
            ("DROP", "TABLE") => self.drop_table(&name(2)),
            ("CALL", _) => {
                let procedure = words[1].split('(').next().unwrap_or_default();
                if let Some(table) = procedure.strip_prefix(STALLING_PROCEDURE) {
                    self.drop_table(table);
                    std::thread::sleep(STALL);
                }
                if let Some(table) = procedure.strip_prefix(FAILING_PROCEDURE) {
                    self.drop_table(table);
                    return self.drop_table(table);
                }
                match procedure.strip_prefix(DROPPING_PROCEDURE) {
                    Some(table) => self.drop_table(table),
                    None => DONE,
                }
            }
            ("INSERT", "INTO") => match lock(&self.shared).tables.get_mut(&name(2)) {
                Some(rows) => {
                    *rows += 1;
                    Answer::Ok { affected: 1 }
                }
                None => unknown(&name(2)),
            },
            ("SHOW", "TABLES") => Answer::Rows {
                names: vec!["Tables_in_shop".to_owned()],
                rows: lock(&self.shared)
                    .tables
                    .keys()
                    .map(|name| vec![name.clone()])
                    .collect(),
            },
            ("SELECT", _) => self.select(sql),
            _ => DONE,
        }
    }

    /// `SELECT VERSION(), @@max_allowed_packet`: one row, each value from its own words.
    fn select(&self, sql: &str) -> Answer {
        let list = sql.split_once(' ').map_or("", |(_, list)| list);
        let names = list
            .split(',')
            .map(|item| item.trim().to_owned())
            .collect::<Vec<_>>();
        let row = names.iter().map(|item| match item.to_lowercase() {
            item if item.contains("version()") => self.version.clone(),
            item if item.contains("max_allowed_packet") => PACKET_LIMIT.to_owned(),
            item if item.contains("wait_timeout") => WAIT_SECONDS.to_owned(),
            _ => "1".to_owned(),
        });
        Answer::Rows {
            rows: vec![row.collect()],
            names,
        }
    }

    fn drop_table(&mut self, name: &str) -> Answer {
        self.commit();
        match lock(&self.shared).tables.remove(name) {
            Some(_) => DONE,
            None => unknown(name),
        }
    }

    fn commit(&mut self) -> Answer {
        self.transaction = None;
        self.savepoint = false;
        DONE
    }

    fn roll_back(&mut self) -> Answer {
        if let Some(before) = self.transaction.take() {
            lock(&self.shared).tables = before;
        }
        self.savepoint = false;
        DONE
    }

    fn status(&self) -> u8 {
        AUTOCOMMIT
            | if self.transaction.is_some() {
                IN_TRANSACTION
            } else {
                0
            }
    }

    fn answer(&mut self, answer: Answer) -> io::Result<()> {
        let status = self.status();
        match answer {
            Answer::Ok { affected } => self.put(&[0, affected, 0, status, 0, 0, 0]),
            Answer::Error((code, state), message) => {
                let head = [&[0xff], &code.to_le_bytes()[..], b"#", state.as_bytes()].concat();
                self.put(&[&head, message.as_bytes()].concat())
            }
            Answer::Rows { names, rows } => {
                let end = [0xfe, 0, 0, status, 0];
                self.put(&[byte(names.len())])?;
                for name in &names {
                    let mut column = Vec::new();
                    for text in ["def", "", "", "", name, name] {
                        put_text(&mut column, text);
                    }
                    // The length of what follows, the charset, a width, the type, and no flags.
                    column.extend([12, UTF8MB4, 0, 0, 1, 0, 0, VAR_STRING, 0, 0, 0, 0, 0]);
                    self.put(&column)?;
                }
                self.put(&end)?;
                for row in &rows {
                    let mut packet = Vec::new();
                    for value in row {
                        put_text(&mut packet, value);
                    }
                    self.put(&packet)?;
                }
                self.put(&end)
            }
        }
    }

    fn put(&mut self, payload: &[u8]) -> io::Result<()> {
        let length = u32::try_from(payload.len())
            .unwrap_or(u32::MAX)
            .to_le_bytes();
        let head = [length[0], length[1], length[2], self.sequence];
        self.sequence = self.sequence.wrapping_add(1);
        self.stream.write_all(&[&head, payload].concat())
    }

    fn take(&mut self) -> io::Result<Vec<u8>> {
        let mut head = [0; 4];
        self.stream.read_exact(&mut head)?;
        self.sequence = head[3].wrapping_add(1);
        let length = u32::from_le_bytes([head[0], head[1], head[2], 0]);
        let mut payload = vec![0; length as usize];
        self.stream.read_exact(&mut payload)?;
        Ok(payload)
    }
}

fn unknown(name: &str) -> Answer {
    Answer::Error(UNKNOWN_TABLE, format!("Unknown table 'shop.{name}'"))
}

/// A length this fake never exceeds: its names and values are short.
fn byte(length: usize) -> u8 {
    u8::try_from(length).unwrap_or(250)
}

fn put_text(packet: &mut Vec<u8>, text: &str) {
    packet.push(byte(text.len()));
    packet.extend(text.as_bytes());
}
