//! The servers the live SQL tests run against (record 131): `PREMAN_SQL_*_URL` from the
//! environment, then from the repository's `.env.local`.
//!
//! A server on another machine is shared. There every test gets a `preman_run_*` database of its
//! own, dropped when the test ends, and [`LiveUrl::is_shared`] tells a test that changes the whole
//! server to leave it alone. A url on this machine is used as written, unless it names no database.

use std::ops::Deref;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use mysql_async::prelude::Queryable as _;
use preman_sql_url::Database;

const ENV_FILE: &str = ".env.local";
const LOOPBACK_HOSTS: [&str; 4] = ["127.0.0.1", "localhost", "::1", "[::1]"];
const SCRATCH_PREFIX: &str = "preman_run_";
/// How old a scratch database is when the run that made it is surely gone.
const STALE_AFTER: Duration = Duration::from_secs(6 * 60 * 60);
const ADMIN_TIMEOUT: Duration = Duration::from_secs(30);

static NEXT_SCRATCH: AtomicU32 = AtomicU32::new(0);

/// The url a test connects with. Its scratch database, when it has one, goes when this is dropped.
pub struct LiveUrl {
    url: String,
    shared: bool,
    scratch: Option<Scratch>,
}

impl LiveUrl {
    /// Whether other people use this server, so nothing outside the test's database may change.
    pub fn is_shared(&self) -> bool {
        self.shared
    }

    /// Runs `script` in the scratch database. A database the url named is seeded by hand.
    pub fn seed_scratch(&self, script: &str) {
        if self.scratch.is_some() {
            let statements = script.split(";\n").map(str::trim);
            let statements = statements.filter(|sql| !sql.is_empty()).map(str::to_owned);
            admin(&self.url, statements.collect()).expect("the scratch database is seeded");
        }
    }
}

impl Deref for LiveUrl {
    type Target = str;

    fn deref(&self) -> &str {
        &self.url
    }
}

struct Scratch {
    server: String,
    name: String,
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let drop = format!("DROP DATABASE IF EXISTS {}", self.name);
        // A panic here would hide the test's own.
        if let Err(error) = admin(&self.server, vec![drop]) {
            eprintln!("{} was not dropped: {error}", self.name);
        }
    }
}

/// The server named by the variable `name`, or `None` when it is not set.
pub fn live_url(name: &str) -> Option<LiveUrl> {
    let url = setting(name)?;
    let mut parts = preman_sql_url::parse(&url)
        .unwrap_or_else(|| panic!("{name} is not a url preman can read"));
    let shared = !LOOPBACK_HOSTS.contains(&parts.host.as_str());
    if parts.database.is_some_and(Database::is_postgres) {
        assert!(
            !shared,
            "{name}: the live tests only take a Postgres on this machine"
        );
    } else if shared || parts.name.is_empty() {
        parts.name = String::new();
        let server = parts.compose();
        parts.name = create_scratch(&server).unwrap_or_else(|error| panic!("{name}: {error}"));
        return Some(LiveUrl {
            url: parts.compose(),
            shared,
            scratch: Some(Scratch {
                server,
                name: parts.name,
            }),
        });
    }
    Some(LiveUrl {
        url,
        shared,
        scratch: None,
    })
}

fn setting(name: &str) -> Option<String> {
    let from_file = || {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let text = std::fs::read_to_string(root.join(ENV_FILE)).ok()?;
        text.lines().find_map(|line| {
            let (key, value) = line.split_once('=')?;
            let value = value.trim().trim_matches('"').trim_matches('\'');
            (key.trim() == name).then(|| value.to_owned())
        })
    };
    // Set but empty turns off a server the file names.
    std::env::var(name)
        .ok()
        .or_else(from_file)
        .filter(|url| !url.is_empty())
}

/// Makes a scratch database, and drops those an interrupted run left behind.
fn create_scratch(server: &str) -> Result<String, String> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| error.to_string())?;
    let name = format!(
        "{SCRATCH_PREFIX}{:x}_{:x}_{}",
        now.as_secs(),
        std::process::id(),
        NEXT_SCRATCH.fetch_add(1, Ordering::Relaxed)
    );
    let databases = admin(server, vec!["SHOW DATABASES".to_owned()])?;
    let mut statements: Vec<String> = databases
        .iter()
        .filter(|database| made_at(database).is_some_and(|made| made + STALE_AFTER < now))
        .map(|database| format!("DROP DATABASE IF EXISTS {database}"))
        .collect();
    statements.push(format!("CREATE DATABASE {name} DEFAULT CHARSET utf8mb4"));
    admin(server, statements)?;
    Ok(name)
}

/// When the scratch database `name` was made; `None` for any name [`create_scratch`] does not give.
fn made_at(name: &str) -> Option<Duration> {
    let mut words = name.strip_prefix(SCRATCH_PREFIX)?.split('_');
    let made = u64::from_str_radix(words.next()?, 16).ok()?;
    u32::from_str_radix(words.next()?, 16).ok()?;
    words.next()?.parse::<u32>().ok()?;
    words.next().is_none().then(|| Duration::from_secs(made))
}

/// Runs `statements` on one connection and returns the first column of the last one's rows. It has
/// a thread of its own because a test may already be inside a runtime.
fn admin(url: &str, statements: Vec<String>) -> Result<Vec<String>, String> {
    let (_, rest) = url.split_once("://").ok_or("a url has a scheme")?;
    let url = format!("mysql://{rest}");
    let work = async move {
        let opts = mysql_async::Opts::from_url(&url).map_err(|error| error.to_string())?;
        let mut conn = mysql_async::Conn::new(opts)
            .await
            .map_err(|error| error.to_string())?;
        let mut rows = Vec::new();
        for sql in statements {
            rows = conn
                .query(&sql)
                .await
                .map_err(|error| format!("{sql}: {error}"))?;
        }
        conn.disconnect().await.map_err(|error| error.to_string())?;
        Ok(rows)
    };
    std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| error.to_string())?
            .block_on(async { tokio::time::timeout(ADMIN_TIMEOUT, work).await })
            .map_err(|_| "the server did not answer in time".to_owned())?
    })
    .join()
    .map_err(|_| "the connection panicked".to_owned())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn given_a_database_name_when_read_then_only_a_scratch_one_has_an_age() {
        assert_eq!(
            made_at("preman_run_6954a0b1_1f2e_12"),
            Some(Duration::from_secs(0x6954_a0b1))
        );
        for name in [
            "shop",
            "preman_run_",
            "preman_run_6954a0b1",
            "preman_run_6954a0b1_1f2e",
            "preman_run_6954a0b1_1f2e_12_x",
            "preman_run_notes_1f2e_12",
            "tc_run_6954a0b1_1f2e_12",
        ] {
            assert_eq!(made_at(name), None, "{name}");
        }
    }
}
