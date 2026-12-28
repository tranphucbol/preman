//! The credentials preman sent or received while it runs, by value (record 153). A server, a script
//! or a failed test repeats them under any name and in any shape, which the rules on names in
//! `headers` and `secrets` cannot all know. They are kept in memory only.

use std::collections::{HashSet, VecDeque};
use std::sync::{Mutex, PoisonError};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

use super::headers::{AUTH_SCHEMES, is_open};
use super::secrets::{covered, decoded, hidden_text, mask_fields};

/// Spellings kept, of which one credential has several; the oldest go first.
const KEPT: usize = 256;
/// A shorter value is a part of ordinary words, and hiding it everywhere would eat them.
const SHORTEST: usize = 8;
/// The longest value looked for, and so how much more of a text is read before it is cut.
pub(super) const LONGEST: usize = 8 * 1024;
/// Placeholders and plain words that are sent as a credential by mistake or on a developer's machine.
const COMMON: [&str; 7] = [
    "password",
    "undefined",
    "localhost",
    "anonymous",
    "username",
    "changeme",
    "accepted",
];
const COOKIES: [&str; 2] = ["cookie", "set-cookie"];

/// A name and the value under it.
pub(super) type Found = (String, String);

#[derive(Default)]
pub struct Known(Mutex<VecDeque<String>>);

impl Known {
    /// Keeps the credentials of the headers and the urls in `value`.
    pub(super) fn learn(&self, value: &Value) {
        let mut found = Vec::new();
        mask_fields(&mut value.clone(), "", &mut found);
        self.keep(&found);
    }

    pub(super) fn keep(&self, found: &[Found]) {
        let mut kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        for form in found.iter().flat_map(|(name, value)| forms(name, value)) {
            if !kept.contains(&form) {
                if kept.len() == KEPT {
                    kept.pop_front();
                }
                kept.push_back(form);
            }
        }
    }

    /// These and all of `found`, for one answer: a long one may hold more than are kept.
    pub(super) fn with(&self, found: &[Found]) -> Self {
        let kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let mut seen: HashSet<String> = kept.iter().cloned().collect();
        let mut all = kept.clone();
        for form in found.iter().flat_map(|(name, value)| forms(name, value)) {
            if seen.insert(form.clone()) {
                all.push_back(form);
            }
        }
        Self(Mutex::new(all))
    }

    /// Where the kept values are in `text`.
    pub(super) fn ranges(&self, text: &str) -> Vec<(usize, usize)> {
        let kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        kept.iter()
            .flat_map(|value| text.match_indices(value.as_str()).map(|(at, _)| (at, at + value.len())))
            .collect()
    }

    /// `text` masked and then cut to about `limit` bytes, and whether it was cut. The other way round, a
    /// credential the cut goes through would not be known for one.
    pub(super) fn clip(&self, text: &str, limit: usize) -> (String, bool) {
        let near = &text[..text.floor_char_boundary(limit + LONGEST)];
        let end = near.floor_char_boundary(limit);
        (covered(near, 0, end, &hidden_text(self, near)), text.len() > limit)
    }
}

/// The spellings of a header's or a parameter's value that may come back: its credential without the
/// scheme before it, a login's password, each cookie's value, and each of them encoded.
fn forms(name: &str, value: &str) -> Vec<String> {
    let value = value.trim();
    let mut parts = vec![value.to_owned(), decoded(value)];
    if let Some((scheme, rest)) = value.split_once(' ')
        && AUTH_SCHEMES.iter().any(|known| scheme.eq_ignore_ascii_case(known))
    {
        parts.push(rest.trim().to_owned());
        let login = STANDARD
            .decode(rest.trim())
            .ok()
            .and_then(|login| String::from_utf8(login).ok());
        if let Some((_, password)) = login.as_deref().and_then(|login| login.split_once(':')) {
            parts.push(password.to_owned());
        }
    }
    if COOKIES.iter().any(|cookie| name.eq_ignore_ascii_case(cookie)) {
        // What follows the first `;` of a `Set-Cookie` says how to keep it.
        let of = if name.eq_ignore_ascii_case(COOKIES[0]) {
            usize::MAX
        } else {
            1
        };
        let values = value.split(';').take(of).filter_map(|cookie| cookie.split_once('='));
        parts.extend(values.map(|(_, value)| value.trim().to_owned()));
    }
    let mut forms = Vec::new();
    for part in parts {
        let written = json!(part).to_string();
        for form in [written[1..written.len() - 1].to_owned(), percent_encoded(&part), part] {
            let is_common = COMMON.iter().any(|word| form.eq_ignore_ascii_case(word));
            if (SHORTEST..=LONGEST).contains(&form.len()) && !is_common && !is_open(&form) && !forms.contains(&form) {
                forms.push(form);
            }
        }
    }
    forms
}

/// As `encodeURIComponent` writes it.
fn percent_encoded(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn given_what_was_sent_when_a_text_repeats_it_then_it_is_found_in_every_spelling() {
        let known = Known::default();
        known.learn(&json!({ "sent": {
            "url": "https://ann:pass-word-1@a.test/?token=query%2Fvalue",
            "headers": [["Authorization", "Basic Ym9iOmJhc2ljLXBhc3M="], ["Cookie", "a=1; sid=cookie-value"], ["X-Trace", "trace-value"]],
        } }));

        for text in [
            "pass-word-1",
            "query/value",
            "query%2Fvalue",
            "basic-pass",
            "cookie-value",
            "Ym9iOmJhc2ljLXBhc3M=",
        ] {
            let (shown, cut) = known.clip(&format!("it was <{text}> there"), 1024);
            assert!(shown == "it was <••••••> there" && !cut, "{shown}");
        }
        assert_eq!(known.clip("trace-value and a=1", 1024).0, "trace-value and a=1");
    }

    #[test]
    fn given_a_short_value_when_a_text_repeats_it_then_the_text_stays() {
        let known = Known::default();
        known.learn(&json!({ "headers": [["X-Token", "test"]] }));

        assert_eq!(known.clip("the latest test", 1024).0, "the latest test");
        known.learn(&json!({ "headers": [
            ["Authorization", "Basic YWRtaW46cGFzc3dvcmQ="], ["X-Token", "Bearer undefined"], ["Cookie", "host=localhost"],
        ] }));
        let text = "password is undefined at localhost";
        assert_eq!(known.clip(text, 1024).0, text);
    }

    #[test]
    fn given_more_values_than_are_kept_when_learnt_then_the_oldest_go() {
        let known = Known::default();
        for index in 0..=KEPT {
            known.learn(&json!({ "headers": [["X-Token", format!("value-{index:04}")]] }));
        }

        assert!(known.ranges("value-0000").is_empty());
        assert_eq!(known.ranges(&format!("value-{KEPT:04}")), [(0, 10)]);
    }
}
