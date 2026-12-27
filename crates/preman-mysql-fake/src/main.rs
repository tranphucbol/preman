//! `preman-mysql-fake [port] [table...]`: the fake server on its own, for the desktop's e2e specs. It
//! serves until it is stopped.

use preman_mysql_fake::FakeMysql;

const DEFAULT_PORT: u16 = 3306;
const VERSION: &str = "8.4.13";

fn main() -> std::io::Result<()> {
    let mut port = DEFAULT_PORT;
    let mut tables = Vec::new();
    for argument in std::env::args().skip(1) {
        match argument.parse() {
            Ok(number) => port = number,
            Err(_) => tables.push(argument),
        }
    }
    let tables = tables.iter().map(String::as_str).collect::<Vec<_>>();
    let server = FakeMysql::start(port, VERSION, &tables)?;
    println!("fake MySQL on {}", server.url());
    loop {
        std::thread::park();
    }
}
