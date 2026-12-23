use std::fmt;
use std::ops::Range;

use preman_errors::PremanError;
use preman_sql_url::{MASKED_PASSWORD, masked, token_name};
use serde::{Deserialize, Serialize};

use crate::is_literal;

const SCHEMES: [&str; 2] = ["redis", "rediss"];
const SCHEME_END: &str = "://";
const USER_END: char = '@';
const PASSWORD_START: char = ':';
const PORT_START: char = ':';
const TOKEN_OPEN: &str = "{{";
const SERVER_ENDS: [char; 3] = ['/', '?', '#'];
const SHAPE: &str = "write it as redis://user:password@host:6379/0, or rediss:// for TLS";

/// A Redis server: `redis[s]://[[user]:password@]host[:port][/database]` (record 138).
///
/// Its login ends at the last `@`, as a run reads it: a password written with a `/` in it is still
/// all password, where splitting at the first `/` would show half of it as the host.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RedisConnection {
    pub url: String,
}

impl RedisConnection {
    pub(crate) fn texts_mut(&mut self) -> Vec<(&'static str, &mut String)> {
        vec![("url", &mut self.url)]
    }

    /// Whether `url` can only be a Redis one.
    pub fn owns(url: &str) -> bool {
        url.split_once(SCHEME_END).is_some_and(|(scheme, _)| {
            SCHEMES
                .iter()
                .any(|known| scheme.eq_ignore_ascii_case(known))
        })
    }

    /// `host:port` as the url writes it, without its login. `None` when a password stands where the
    /// port does.
    pub fn place(&self) -> Option<&str> {
        if self.misplaced_password().is_some() {
            return None;
        }
        let start = self
            .login()
            .map(|login| login.end + USER_END.len_utf8())
            .or_else(|| self.after_scheme())?;
        let server = &self.url[start..];
        let end = server.find(SERVER_ENDS).unwrap_or(server.len());
        Some(&server[..end]).filter(|place| !place.is_empty())
    }

    pub fn host(&self) -> Option<&str> {
        let place = self.place()?;
        match place.rsplit_once(PORT_START) {
            // The colons inside an IPv6 address are its own.
            Some((host, port)) if !port.contains(']') => Some(host),
            _ => Some(place),
        }
    }

    pub fn password(&self) -> Option<&str> {
        self.password_span().map(|span| &self.url[span])
    }

    pub(crate) fn literal_password(&self) -> Option<String> {
        self.password()
            .filter(|password| is_literal(password))
            .map(str::to_owned)
    }

    pub(crate) fn set_password(&mut self, value: &str) {
        if let Some(span) = self.password_span() {
            self.url.replace_range(span, value);
        }
    }

    /// The url as it may be shown. Two passwords the shared mask cannot know are masked here: a lone
    /// word before the `@`, which redis-cli reads as the password, and one with its host forgotten.
    pub fn masked_url(&self) -> String {
        let mut url = self.url.clone();
        if self.password_span().is_none()
            && let Some(span) = self.before_host().or_else(|| self.misplaced_password())
            && !span.is_empty()
            && token_name(&url[span.clone()]).is_none()
        {
            url.replace_range(span, MASKED_PASSWORD);
        }
        masked(&url)
    }

    pub(crate) fn check(&self) -> Result<(), PremanError> {
        let scheme = self
            .url
            .split_once(SCHEME_END)
            .map_or(self.url.as_str(), |(scheme, _)| scheme);
        if scheme.contains(TOKEN_OPEN) || Self::owns(&self.url) {
            return Ok(());
        }
        Err(PremanError::new(format!(
            "connection url \"{}\" is not a Redis url",
            self.masked_url()
        ))
        .with_details([SHAPE]))
    }

    fn after_scheme(&self) -> Option<usize> {
        self.url.find(SCHEME_END).map(|at| at + SCHEME_END.len())
    }

    /// What stands before the last `@`.
    fn login(&self) -> Option<Range<usize>> {
        self.after_scheme().and_then(|_| self.before_host())
    }

    /// The login, also of a url whose scheme is missing.
    fn before_host(&self) -> Option<Range<usize>> {
        let start = self.after_scheme().unwrap_or(0);
        let end = self.url[start..].rfind(USER_END)? + start;
        Some(start..end)
    }

    /// `redis://app:hunter2`, the host forgotten: what stands as the port is no number, so it may be
    /// a password. It runs to the end of the url, since a password may hold a `/`.
    fn misplaced_password(&self) -> Option<Range<usize>> {
        if self.before_host().is_some() {
            return None;
        }
        let start = self.after_scheme().unwrap_or(0);
        let server = &self.url[start..];
        let server = &server[..server.find(SERVER_ENDS).unwrap_or(server.len())];
        // The colons inside an IPv6 address are its own.
        let host_end = server.find(']').unwrap_or(0);
        let port = server[host_end..].find(PORT_START)? + host_end + PORT_START.len_utf8();
        let written = server[port..].split(TOKEN_OPEN).next().unwrap_or_default();
        (!written.bytes().all(|byte| byte.is_ascii_digit())).then(|| start + port..self.url.len())
    }

    fn password_span(&self) -> Option<Range<usize>> {
        let login = self.login()?;
        let colon = self.url[login.clone()].find(PASSWORD_START)? + login.start;
        Some(colon + PASSWORD_START.len_utf8()..login.end)
    }
}

impl fmt::Debug for RedisConnection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RedisConnection")
            .field("url", &self.masked_url())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn redis(url: &str) -> RedisConnection {
        RedisConnection { url: url.into() }
    }

    #[test]
    fn given_redis_urls_when_masked_then_only_a_written_password_is_hidden() {
        for (url, shown) in [
            ("redis://app:s3/c@r@h:6380/1", "redis://app:•••••@h:6380/1"),
            (
                "rediss://app:s3?c#r@h:6380/1",
                "rediss://app:•••••@h:6380/1",
            ),
            ("rediss://:pw@h", "rediss://:•••••@h"),
            ("redis://pw@h", "redis://•••••@h"),
            ("redis://app:{{pw}}@h", "redis://app:{{pw}}@h"),
            ("redis://app:a{{pw}}@h", "redis://app:•••••@h"),
            ("redis://app:@h", "redis://app:@h"),
            ("redis://h:6379", "redis://h:6379"),
            ("redis://h/0?password=hunter2", "redis://h/0?password=•••••"),
            ("{{cacheUrl}}", "{{cacheUrl}}"),
            ("redis://app:hunter2", "redis://app:•••••"),
            ("redis://app:hun/ter2", "redis://app:•••••"),
            ("redis://app:hun{{x}}", "redis://app:•••••"),
            ("hunter2@h", "•••••@h"),
            ("localhost:6379", "localhost:6379"),
            ("redis://[::1]:6379/0", "redis://[::1]:6379/0"),
            ("redis://{{address}}/2", "redis://{{address}}/2"),
            ("redis://h:{{port}}/0", "redis://h:{{port}}/0"),
        ] {
            assert_eq!(redis(url).masked_url(), shown);
        }
    }

    #[test]
    fn given_redis_urls_when_placed_then_the_login_never_shows() {
        for (url, place, host) in [
            ("redis://app:s3/c@r@h:6380/1", Some("h:6380"), Some("h")),
            ("redis://app:s3?c#r@h:6380/1", Some("h:6380"), Some("h")),
            ("redis://h", Some("h"), Some("h")),
            ("redis://[::1]:7000/1", Some("[::1]:7000"), Some("[::1]")),
            ("redis://[::1]", Some("[::1]"), Some("[::1]")),
            (
                "redis://:pw@{{host}}:6379",
                Some("{{host}}:6379"),
                Some("{{host}}"),
            ),
            ("redis://:pw@/0", None, None),
            ("redis://app:hunter2", None, None),
            ("redis://app:hun/ter2", None, None),
            ("redis://h:{{port}}/0", Some("h:{{port}}"), Some("h")),
            ("{{cacheUrl}}", None, None),
        ] {
            assert_eq!(redis(url).place(), place, "{url}");
            assert_eq!(redis(url).host(), host, "{url}");
        }
    }

    #[test]
    fn given_urls_when_checked_then_only_one_that_cannot_be_redis_is_refused() {
        for url in [
            "redis://h",
            "REDISS://h",
            "{{cacheUrl}}",
            "{{scheme}}://h",
            "redis://{{host}}",
        ] {
            assert_eq!(redis(url).check(), Ok(()), "{url}");
        }
        for url in ["", "localhost:6379", "mysql://app:hunter2@h/db"] {
            let error = redis(url).check().expect_err(url);
            assert!(error.message.ends_with("is not a Redis url"));
            assert!(!error.message.contains("hunter2"));
        }
    }
}
