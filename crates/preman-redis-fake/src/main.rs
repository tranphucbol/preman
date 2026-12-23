//! `preman-redis-fake [port] [login=user:password] [stall=COMMAND] [old]`: the fake server on its own,
//! to try the CLI against by hand. A `login=user:password` argument makes every connection log in as
//! that user, and `old` makes it answer as Redis 5 does.
//! `stall=BLPOP` leaves that command without an answer. It serves until it is stopped.

use preman_redis_fake::{FakeRedis, FakeRedisOptions};

const DEFAULT_PORT: u16 = 6379;
const LOGIN_ARGUMENT: &str = "login=";
const STALL_ARGUMENT: &str = "stall=";
const OLD_ARGUMENT: &str = "old";

fn main() -> std::io::Result<()> {
    let mut options = FakeRedisOptions {
        port: DEFAULT_PORT,
        ..FakeRedisOptions::default()
    };
    for argument in std::env::args().skip(1) {
        if let Ok(port) = argument.parse() {
            options.port = port;
        } else if let Some((user, password)) = argument
            .strip_prefix(LOGIN_ARGUMENT)
            .and_then(|login| login.split_once(':'))
        {
            options.login = Some((user.to_owned(), password.to_owned()));
        } else if let Some(command) = argument.strip_prefix(STALL_ARGUMENT) {
            options.stalled.push(command.to_uppercase());
        } else if argument == OLD_ARGUMENT {
            options.resp2_only = true;
        }
    }
    let user = options.login.as_ref().map(|(user, _)| user.clone());
    let server = FakeRedis::start(options)?;
    match user {
        Some(user) => println!("fake Redis on {}, login as {user}", server.address()),
        None => println!("fake Redis on {}", server.address()),
    }
    loop {
        std::thread::park();
    }
}
