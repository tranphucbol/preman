//! Where a connection url points: `redis[s]://[[user]:password@]host[:port][/database]`.

use std::fmt;

use preman_errors::PremanError;
pub use preman_sql_url::MASKED_PASSWORD;
use preman_sql_url::masked_login;

const PLAIN_SCHEME: &str = "redis";
const TLS_SCHEME: &str = "rediss";
const SCHEME_END: &str = "://";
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
}

/// Leaves the password out, so an address can stand in an assertion or a log.
impl fmt::Debug for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Address")
            .field("tls", &self.tls)
            .field("host", &self.host)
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
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }

    /// Reads a url whose variables are resolved.
    pub fn parse(url: &str) -> Result<Self, PremanError> {
        let (tls, rest) = split_scheme(url).ok_or_else(|| {
            PremanError::new(format!(
                "connection url \"{}\" is not a Redis url",
                mask_password(url)
            ))
            .with_details([SHAPE])
        })?;
        let refuse = |reason: String| {
            PremanError::new(format!(
                "connection url \"{}\" {reason}",
                mask_password(url)
            ))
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
                .map_err(|_| refuse(format!("names database \"{database}\", not a number")))?
        };
        let (host, port) = split_port(host_port);
        if host.is_empty() {
            return Err(refuse("names no host".to_owned()));
        }
        let port = match port {
            None | Some("") => DEFAULT_PORT,
            Some(port) => port
                .parse()
                .map_err(|_| refuse(format!("has port \"{port}\", not a port number")))?,
        };
        let (user, password) = match login {
            None | Some("") | Some(":") => (None, None),
            Some(login) => {
                // redis-cli reads a lone word as the password, other clients as the user.
                let Some((user, password)) = login.split_once(PASSWORD_START) else {
                    return Err(PremanError::new(format!(
                        "connection url \"{}\" has one word before the @, which could be a user or a password",
                        mask_password(url)
                    ))
                    .with_details([
                        "write redis://:password@host for a password alone, or redis://user:password@host",
                    ]));
                };
                let user = percent_decode(user)
                    .ok_or_else(|| refuse("has a user that is not UTF-8".to_owned()))?;
                let password = percent_decode(password)
                    .ok_or_else(|| refuse("has a password that is not UTF-8".to_owned()))?;
                (Some(user).filter(|user| !user.is_empty()), Some(password))
            }
        };
        Ok(Self {
            tls,
            host: host.to_owned(),
            port,
            user,
            password,
            database,
        })
    }
}

/// Whether `url` starts with a Redis scheme, case aside.
pub fn is_redis_url(url: &str) -> bool {
    split_scheme(url).is_some()
}

/// `url` with its passwords replaced, one written as a parameter too. A lone word before the `@` is
/// masked as well, since it may be one.
pub fn mask_password(url: &str) -> String {
    masked_login(&mask_before_host(url))
}

fn mask_before_host(url: &str) -> String {
    let start = url.find(SCHEME_END).map_or(0, |at| at + SCHEME_END.len());
    let Some(end) = url.rfind(USER_END).filter(|end| *end >= start) else {
        return url.to_owned();
    };
    let login = &url[start..end];
    let shown = match login.split_once(PASSWORD_START) {
        Some((_, "")) => return url.to_owned(),
        Some((user, _)) => format!("{user}{PASSWORD_START}{MASKED_PASSWORD}"),
        None if login.is_empty() => String::new(),
        None => MASKED_PASSWORD.to_owned(),
    };
    format!("{}{shown}{}", &url[..start], &url[end..])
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

/// `text` with every occurrence of `secret` masked. An empty secret hides nothing.
pub(crate) fn hide(text: &str, secret: &str) -> String {
    if secret.is_empty() {
        return text.to_owned();
    }
    text.replace(secret, MASKED_PASSWORD)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn address(url: &str) -> Address {
        Address::parse(url).unwrap_or_else(|error| panic!("{url}: {}", error.message))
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
            ("redis://u:hunter2@h:port", "has port \"port\""),
            ("redis://u:hunter2@h:99999", "has port \"99999\""),
            ("redis://u:hunter2@h/orders", "names database \"orders\""),
            (
                "redis://u:hunter2@h/0?protocol=2",
                "has \"?\" after the database",
            ),
            (
                "redis://h/0?password=hunter2",
                "has \"?\" after the database",
            ),
            ("redis://u:hunter2@h/0#x", "has \"#\" after the database"),
            ("redis://hunter2@h", "could be a user or a password"),
        ] {
            let error = Address::parse(url).expect_err(url);
            assert!(error.message.contains(reason), "{}", error.message);
            assert!(!error.message.contains("hunter2"), "{}", error.message);
            assert!(!error.details.is_empty());
        }
    }

    #[test]
    fn given_urls_when_masked_then_only_the_password_is_hidden() {
        assert_eq!(
            mask_password("redis://app:s3/c?d#e@r@h/1"),
            "redis://app:•••••@h/1"
        );
        assert_eq!(mask_password("redis://:pw@h"), "redis://:•••••@h");
        assert_eq!(mask_password("redis://pw@h"), "redis://•••••@h");
        assert_eq!(mask_password("redis://app:@h"), "redis://app:@h");
        assert_eq!(mask_password("redis://h:6379"), "redis://h:6379");
        assert_eq!(
            mask_password("redis://app:pw@h/0?password=hunter2"),
            "redis://app:•••••@h/0?password=•••••"
        );
        let shown = format!("{:?}", address("redis://app:hunter2@h"));
        assert!(!shown.contains("hunter2"), "{shown}");
    }
}
