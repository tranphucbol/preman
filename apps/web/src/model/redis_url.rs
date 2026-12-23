//! A Redis connection's url as the fields of its form (record 138).
//!
//! The shared split ends the login at the first `/`. A Redis login ends at the last `@`, so a
//! password written with a `/` in it is escaped before the split, and never shows as the host.

use protocol::connection::RedisConnection;
use protocol::connection::url::{self, Tls, UrlParts};

use super::connection::{Part, TLS_VERIFY};

/// What an empty form edits.
pub const BLANK: &str = "redis://";
const PLAIN: &str = "redis";
const ENCRYPTED: &str = "rediss";
const SCHEME_END: &str = "://";
const EMPTY_LOGIN: &str = "://:@";
const ESCAPES: [(char, &str); 3] = [('/', "%2F"), ('?', "%3F"), ('#', "%23")];

pub fn owns(url: &str) -> bool {
    RedisConnection::owns(url)
}

/// The url's fields; an empty url has empty ones, and a url of another kind has none.
pub fn parts(url: &str) -> Option<UrlParts> {
    let url = if url.trim().is_empty() { BLANK } else { url };
    if owns(url) { url::parse(&splittable(url)) } else { None }
}

/// The url with one field set.
pub fn with_part(url: &str, part: Part, value: &str) -> Option<String> {
    let mut text = splittable(url);
    // A user without a password keeps its colon: a lone word before the `@` is a password to
    // redis-cli and a user to other clients, so a run refuses it.
    if matches!(part, Part::User | Part::Password) && !text.contains('@') {
        text = text.replacen(SCHEME_END, EMPTY_LOGIN, 1);
    }
    let mut parts = url::parse(&text)?;
    part.set(&mut parts, value);
    Some(parts.compose().replacen(EMPTY_LOGIN, SCHEME_END, 1))
}

/// `rediss` always checks the certificate, so TLS is on or off and nothing between.
pub fn tls(parts: &UrlParts) -> Option<Tls> {
    if parts.scheme.eq_ignore_ascii_case(ENCRYPTED) {
        Some(Tls::VerifyIdentity)
    } else {
        parts.scheme.eq_ignore_ascii_case(PLAIN).then_some(Tls::Off)
    }
}

pub fn with_tls(url: &str, value: &str) -> Option<String> {
    let scheme = if value == TLS_VERIFY { ENCRYPTED } else { PLAIN };
    let (_, rest) = url.split_once(SCHEME_END)?;
    Some(format!("{scheme}{SCHEME_END}{rest}"))
}

fn splittable(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once(SCHEME_END) else {
        return url.to_owned();
    };
    let Some((login, server)) = rest.rsplit_once('@') else {
        return url.to_owned();
    };
    let login = ESCAPES
        .iter()
        .fold(login.to_owned(), |login, (raw, escaped)| login.replace(*raw, escaped));
    let colon = if login.contains(':') { "" } else { ":" };
    format!("{scheme}{SCHEME_END}{colon}{login}@{server}")
}

#[cfg(test)]
mod tests {
    use super::super::connection::{TLS_OFF, shown_url, typed_url};
    use super::*;

    const SESSIONS: &str = "rediss://sessions_app:{{sessionsPw}}@localhost:6380/0";

    #[test]
    fn given_a_redis_url_when_split_then_every_field_reads_from_it() {
        let read = |url: &str| {
            parts(url).map(|parts| {
                [Part::Host, Part::Port, Part::User, Part::Password, Part::Database].map(|part| part.get(&parts))
            })
        };
        let fields = |each: [&str; 5]| Some(each.map(str::to_owned));
        assert_eq!(
            read(SESSIONS),
            fields(["localhost", "6380", "sessions_app", "{{sessionsPw}}", "0"])
        );
        assert_eq!(read(""), fields(["", "", "", "", ""]));
        assert_eq!(
            read("redis://app:s3/c?d#e@r@h:1/2"),
            fields(["h", "1", "app", "s3/c?d#e@r", "2"])
        );
        assert_eq!(
            read("redis://pw@h"),
            fields(["h", "", "", "pw", ""]),
            "never shown as a user"
        );
        assert_eq!(read("mysql://app@db/orders"), None);
        assert_eq!(read("{{cacheUrl}}"), None);
    }

    #[test]
    fn given_an_empty_form_when_filled_then_the_url_grows_field_by_field() {
        let set = |url: &str, part, value| with_part(url, part, value).unwrap_or_default();
        let host = set(BLANK, Part::Host, "localhost");
        assert_eq!(host, "redis://localhost");
        let user = set(&host, Part::User, "app");
        assert_eq!(user, "redis://app:@localhost");
        let password = set(&user, Part::Password, "{{pw}}");
        let database = set(&password, Part::Database, "2");
        assert_eq!(database, "redis://app:{{pw}}@localhost/2");
        let cleared = set(&set(&database, Part::Password, ""), Part::User, "");
        assert_eq!(cleared, "redis://localhost/2");
        assert_eq!(set(BLANK, Part::User, ""), BLANK);
    }

    #[test]
    fn given_tls_chosen_when_written_then_only_the_scheme_changes() {
        assert_eq!(with_tls(SESSIONS, TLS_OFF), Some(SESSIONS.replace("rediss", "redis")));
        assert_eq!(with_tls(BLANK, TLS_VERIFY).as_deref(), Some("rediss://"));
        assert_eq!(parts(SESSIONS).as_ref().and_then(tls), Some(Tls::VerifyIdentity));
        assert_eq!(parts(BLANK).as_ref().and_then(tls), Some(Tls::Off));
    }

    #[test]
    fn given_a_written_password_when_the_url_is_shown_and_committed_then_it_is_hidden_and_kept() {
        let written = "redis://app:s3/c?r#et@h:6379/1";
        let shown = shown_url(written);
        assert_eq!(shown, "redis://app:•••••@h:6379/1");
        assert_eq!(typed_url(&shown, written), written);
        assert_eq!(
            typed_url(&shown.replace("h:", "h2:"), written),
            "redis://app:s3/c?r#et@h2:6379/1"
        );
    }
}
