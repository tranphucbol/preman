//! The password inside a url, for the kinds whose login is written there.

use preman_sql_url::{escape, parse};

use crate::is_literal;

/// The password written out in `url`, percent-encoded as it stands there; `None` when there is
/// none, or a `{{variable}}` holds it.
pub fn literal_password(url: &str) -> Option<String> {
    parse(url)
        .filter(|parts| is_literal(&parts.password))
        .map(|parts| escape(&parts.password))
}

/// Writes `value` as the password of `url`; a url that does not split stays as it is.
pub fn set_password(url: &mut String, value: &str) {
    if let Some(mut parts) = parse(url) {
        value.clone_into(&mut parts.password);
        *url = parts.compose();
    }
}
