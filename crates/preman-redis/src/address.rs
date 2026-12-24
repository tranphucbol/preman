//! Where a connection url points: `redis[s]://[[user]:password@]host[:port][/database]`.

use std::fmt;

use preman_connection::RedisConnection;
use preman_errors::PremanError;
use preman_sql_url::masked_login;
pub use preman_sql_url::{MASKED_PASSWORD, ResolvedUrl};

const PLAIN_SCHEME: &str = "redis";
const TLS_SCHEME: &str = "rediss";
const SCHEME_END: &str = "://";
/// What a server puts around each argument it repeats: Redis 5 and 6, then 7.
const ARGUMENT_QUOTES: [char; 2] = ['`', '\''];
const LINE_BREAKS: [char; 2] = ['\r', '\n'];
const USER_END: char = '@';
const PASSWORD_START: char = ':';
const DEFAULT_PORT: u16 = 6379;
const SHAPE: &str = "write it as redis://user:password@host:6379/0, or rediss:// for TLS";

/// A connection url, read.
#[derive(Clone, PartialEq, Eq)]
pub struct Address {
    /// `rediss://`: the connection is TLS and the certificate is checked.
    pub tls: bool,
    /// The host without the brackets an IPv6 address has in a url.
    pub host: String,
    pub port: u16,
    pub user: Option<String>,
    pub password: Option<String>,
    /// The database selected after connecting; 0 when the url names none.
    pub database: u32,
    /// The password as the url writes it, `p%40ss` for `p@ss`.
    written_password: Option<String>,
    /// How to show the host and the port when a server named them and not the url.
    announced: Option<Announced>,
}

/// An address a server named, its passwords masked: it can repeat one there.
#[derive(Clone, PartialEq, Eq)]
struct Announced {
    host: String,
    authority: String,
}

/// Leaves the password out, so an address can stand in an assertion or a log.
impl fmt::Debug for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Address")
            .field("tls", &self.tls)
            .field("host", &self.shown_host())
            .field("port", &self.port)
            .field("user", &self.user)
            .field("password", &self.password.as_ref().map(|_| MASKED_PASSWORD))
            .field("database", &self.database)
            .finish()
    }
}

impl Address {
    /// `host:port`, for an error to name the server without its login.
    pub fn authority(&self) -> String {
        match &self.announced {
            Some(announced) => announced.authority.clone(),
            None => join_port(&self.host, self.port),
        }
    }

    /// The password in the forms a server may have it in: decoded, and as the url writes it.
    pub(crate) fn passwords(&self) -> impl Iterator<Item = String> {
        [&self.password, &self.written_password]
            .into_iter()
            .flatten()
            .cloned()
    }

    fn shown_host(&self) -> &str {
        self.announced
            .as_ref()
            .map_or(&self.host, |announced| &announced.host)
    }

    /// This server's login, TLS and database at another address, one that a server named.
    pub(crate) fn announced_at(&self, host: &str, port: u16, secrets: &Secrets) -> Self {
        Self {
            host: host.to_owned(),
            port,
            announced: Some(Announced {
                host: secrets.hide(host),
                authority: secrets.hide(&join_port(host, port)),
            }),
            ..self.clone()
        }
    }

    /// `text` from a library, which may quote the host, with the host as it may be shown.
    pub(crate) fn hide_host(&self, text: &str) -> String {
        match &self.announced {
            Some(announced) => text.replace(&self.host, &announced.host),
            None => text.to_owned(),
        }
    }

    /// Reads a url whose variables are resolved. An error shows the url and quotes no part of it on
    /// its own: in a url that is written wrong, any part may be a piece of the password.
    pub fn parse(url: &ResolvedUrl) -> Result<Self, PremanError> {
        let (tls, rest) = split_scheme(url.as_str()).ok_or_else(|| {
            PremanError::new(format!(
                "connection url \"{}\" is not a Redis url",
                shown_url(url)
            ))
            .with_details([SHAPE])
        })?;
        let refuse = |reason: String| {
            PremanError::new(format!("connection url \"{}\" {reason}", shown_url(url)))
                .with_details([SHAPE])
        };
        // Nothing after the host may hold an `@`, so the last one ends the login even when a
        // variable's password holds `/`, `?` or `@` as it is.
        let (login, server) = match rest.rsplit_once(USER_END) {
            Some((login, server)) => (Some(login), server),
            None => (None, rest),
        };
        if let Some(at) = server.find(['?', '#']) {
            // Only the character: a password may stand in what follows it.
            return Err(refuse(format!(
                "has \"{}\" after the database, which preman does not read",
                &server[at..=at]
            )));
        }
        let (host_port, database) = server.split_once('/').unwrap_or((server, ""));
        let database = if database.is_empty() {
            0
        } else {
            database
                .parse()
                .map_err(|_| refuse("names a database that is not a number".to_owned()))?
        };
        let (host, port) = split_port(host_port);
        if host.is_empty() {
            return Err(refuse("names no host".to_owned()));
        }
        let port = match port {
            None | Some("") => DEFAULT_PORT,
            Some(port) => port
                .parse()
                .map_err(|_| refuse("has a port that is not a port number".to_owned()))?,
        };
        let (user, password, written_password) = match login {
            None | Some("") | Some(":") => (None, None, None),
            Some(login) => {
                // redis-cli reads a lone word as the password, other clients as the user.
                let Some((user, written)) = login.split_once(PASSWORD_START) else {
                    return Err(PremanError::new(format!(
                        "connection url \"{}\" has one word before the @, which could be a user or a password",
                        shown_url(url)
                    ))
                    .with_details([
                        "write redis://:password@host for a password alone, or redis://user:password@host",
                    ]));
                };
                let user = percent_decode(user)
                    .ok_or_else(|| refuse("has a user that is not UTF-8".to_owned()))?;
                let password = percent_decode(written)
                    .ok_or_else(|| refuse("has a password that is not UTF-8".to_owned()))?;
                (
                    Some(user).filter(|user| !user.is_empty()),
                    Some(password),
                    Some(written.to_owned()),
                )
            }
        };
        Ok(Self {
            tls,
            host: host.to_owned(),
            port,
            user,
            password,
            database,
            written_password,
            announced: None,
        })
    }
}

/// `url` as an error, a run or the history may show it.
pub fn shown_url(url: &ResolvedUrl) -> String {
    let shown = RedisConnection {
        url: url.shown().to_owned(),
    };
    masked_login(&shown.masked_url())
}

fn split_scheme(url: &str) -> Option<(bool, &str)> {
    let (scheme, rest) = url.split_once(SCHEME_END)?;
    if scheme.eq_ignore_ascii_case(PLAIN_SCHEME) {
        Some((false, rest))
    } else if scheme.eq_ignore_ascii_case(TLS_SCHEME) {
        Some((true, rest))
    } else {
        None
    }
}

fn join_port(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

fn split_port(host_port: &str) -> (&str, Option<&str>) {
    if let Some(inner) = host_port.strip_prefix('[')
        && let Some((host, after)) = inner.split_once(']')
    {
        return (host, after.strip_prefix(':'));
    }
    match host_port.rsplit_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (host_port, None),
    }
}

/// `%XX` decoded; a `%` that starts no escape stays as written. `None` when the result is not text.
fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let escaped = (bytes[at] == b'%')
            .then(|| bytes.get(at + 1..at + 3))
            .flatten()
            .and_then(crate::command::hex_byte);
        match escaped {
            Some(byte) => {
                out.push(byte);
                at += 3;
            }
            None => {
                out.push(bytes[at]);
                at += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

/// The passwords a run holds, to mask in what a server says.
pub(crate) struct Secrets(Vec<String>);

impl Secrets {
    pub fn new(mut values: Vec<String>) -> Self {
        // One password can hold another: masking the short one first would leave the rest of the
        // long one.
        values.sort_by_key(|value| std::cmp::Reverse(value.len()));
        Self(values)
    }

    pub fn hide(&self, text: &str) -> String {
        self.0
            .iter()
            .fold(text.to_owned(), |text, secret| hide(&text, secret))
    }
}

/// `text` with every occurrence of `secret` masked, and the start of one it was cut in. An empty
/// secret hides nothing.
pub(crate) fn hide(text: &str, secret: &str) -> String {
    if secret.is_empty() {
        return text.to_owned();
    }
    let hidden = hide_cut(&text.replace(secret, MASKED_PASSWORD), secret);
    // An error is one line, so a server writes the line breaks of what it repeats as spaces.
    let one_line = secret.replace(LINE_BREAKS, " ");
    if one_line == secret {
        return hidden;
    }
    hide_cut(&hidden.replace(&one_line, MASKED_PASSWORD), &one_line)
}

/// A server that does not know a command repeats the start of its arguments, each in quotes, and
/// cuts the last one short: the start of a long password.
fn hide_cut(text: &str, secret: &str) -> String {
    for quote in ARGUMENT_QUOTES {
        let Some(quoted) = text.trim_end_matches([',', ' ']).strip_suffix(quote) else {
            continue;
        };
        // The cut may have split a character.
        let quoted = quoted.trim_end_matches(char::REPLACEMENT_CHARACTER);
        let cut = quoted.match_indices(quote).find(|(at, _)| {
            let start = &quoted[at + quote.len_utf8()..];
            !start.is_empty() && secret.starts_with(start)
        });
        if let Some((at, _)) = cut {
            return format!("{}{quote}{MASKED_PASSWORD}{quote}", &text[..at]);
        }
    }
    text.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(url: &str) -> String {
        shown_url(&ResolvedUrl::literal(url))
    }

    fn address(url: &str) -> Address {
        Address::parse(&ResolvedUrl::literal(url))
            .unwrap_or_else(|error| panic!("{url}: {}", error.message))
    }

    #[test]
    fn given_a_full_url_when_parsed_then_every_part_is_read() {
        let read = address("rediss://app:p%40ss@cache.example:6380/3");
        assert!(read.tls);
        assert_eq!(read.host, "cache.example");
        assert_eq!(read.port, 6380);
        assert_eq!(read.user.as_deref(), Some("app"));
        assert_eq!(read.password.as_deref(), Some("p@ss"));
        assert_eq!(read.database, 3);
    }

    #[test]
    fn given_a_bare_host_when_parsed_then_the_defaults_fill_in() {
        for url in [
            "redis://localhost",
            "REDIS://localhost:/",
            "redis://@localhost",
        ] {
            let read = address(url);
            assert_eq!((read.tls, read.port, read.database), (false, 6379, 0));
            assert_eq!((read.user, read.password), (None, None));
        }
        let six = address("redis://[::1]:7000/1");
        assert_eq!((six.host.as_str(), six.port), ("::1", 7000));
        assert_eq!(address("redis://[::1]").host, "::1");
    }

    #[test]
    fn given_a_password_holding_separators_when_parsed_then_the_last_at_ends_it() {
        let read = address("redis://:a/b?c@d:e%zz@localhost:6379/2");
        assert_eq!(read.user, None);
        assert_eq!(read.password.as_deref(), Some("a/b?c@d:e%zz"));
        assert_eq!(read.database, 2);
    }

    #[test]
    fn given_a_url_that_cannot_be_read_when_parsed_then_the_error_says_why_and_hides_the_password()
    {
        for (url, reason) in [
            ("mysql://u:hunter2@h/db", "is not a Redis url"),
            ("localhost:6379", "is not a Redis url"),
            ("redis://u:hunter2@/0", "names no host"),
            ("redis://u:hunter2@h:port", "has a port that is not"),
            ("redis://u:hunter2@h:99999", "has a port that is not"),
            ("redis://u:hunter2@h/orders", "names a database that is not"),
            (
                "redis://u:hunter2@h/0?protocol=2",
                "has \"?\" after the database",
            ),
            (
                "redis://h/0?password=hunter2",
                "has \"?\" after the database",
            ),
            ("redis://u:hunter2@h/0#x", "has \"#\" after the database"),
            ("redis://h/0?auth=hunter2", "has \"?\" after the database"),
            (
                "rediss://h/0?p%61ssword=hunter2",
                "has \"?\" after the database",
            ),
            ("rediss://h/0#hunter2", "has \"#\" after the database"),
            (
                "redis://h/0;password=hunter2",
                "names a database that is not",
            ),
            ("redis://app:hunter2", "has a port that is not"),
            ("redis://hunter2@h", "could be a user or a password"),
        ] {
            let error = Address::parse(&ResolvedUrl::literal(url)).expect_err(url);
            assert!(error.message.contains(reason), "{}", error.message);
            assert!(!error.message.contains("hunter2"), "{}", error.message);
            assert!(!error.details.is_empty());
        }
    }

    #[test]
    fn given_urls_when_masked_then_only_the_password_is_hidden() {
        assert_eq!(shown("redis://app:s3/c?d#e@r@h/1"), "redis://app:•••••@h/1");
        assert_eq!(shown("redis://:pw@h"), "redis://:•••••@h");
        assert_eq!(shown("redis://pw@h"), "redis://•••••@h");
        assert_eq!(shown("redis://app:@h"), "redis://app:@h");
        assert_eq!(shown("redis://h:6379"), "redis://h:6379");
        assert_eq!(
            shown("redis://app:pw@h/0?password=hunter2"),
            "redis://app:•••••@h/0?password=•••••"
        );
        let printed = format!("{:?}", address("redis://app:hunter2@h"));
        assert!(!printed.contains("hunter2"), "{printed}");
    }

    #[test]
    fn given_a_variable_that_would_change_the_url_when_shown_then_its_value_is_still_a_password() {
        for written in ["redis://app:{{pw}}@h/0", "redis://h/0?auth={{pw}}"] {
            let url = ResolvedUrl::read(written, |text| {
                Ok::<_, PremanError>(text.replace("{{pw}}", "hun&ter=2@x/3"))
            })
            .unwrap();
            let shown = shown_url(&url);
            for piece in ["hun", "ter", "x/3"] {
                assert!(!shown.contains(piece), "{written}: {shown}");
            }
        }
    }
}
