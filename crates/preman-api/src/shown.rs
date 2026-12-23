//! The variables a connection is read with, as they may be shown. Masking the finished text is not
//! enough: a password's own `/` or `@` changes where the text seems to end, and one variable can
//! hold a user and its password, or serve as both. So each variable is masked before it is read.

use preman_sql_url::{
    Database, MASKED_PASSWORD, is_port, masked_login, password_tokens, port_tokens, token_names,
};
use preman_vars::store::{Scope, VariableStore};

use crate::variables::scope_holding;

const PASSWORD_FIELD_END: &str = "password";
const BROKERS_FIELD: &str = "brokers";
const SCHEME_END: &str = "://";
const TOKEN_OPEN: &str = "{{";
const LOGIN_END: char = '@';
const PASSWORD_START: char = ':';
const IPV6_START: char = '[';

/// The variables `texts` read, each `(field, text)` as written, with every secret among them
/// masked. A variable is one when any of its uses stands for a password, or when another that is
/// holds the same value.
pub(crate) fn shown_store(store: &VariableStore, texts: &[(&str, String)]) -> VariableStore {
    let mut secret: Vec<String> = Vec::new();
    let mut read: Vec<String> = Vec::new();
    // A broker holds no login, so what stands as its port is never a password.
    let ports = !texts.iter().any(|(field, _)| *field == BROKERS_FIELD);
    for (field, text) in texts {
        if field.ends_with(PASSWORD_FIELD_END) {
            learn(&mut secret, token_names(text));
        } else {
            learn(&mut secret, secret_tokens(store, text, ports));
        }
        learn(&mut read, token_names(text));
    }
    let mut at = 0;
    while at < read.len() {
        if let Some(value) = store.get(&read[at]) {
            learn(&mut read, token_names(value));
            learn(&mut secret, secret_tokens(store, value, ports));
        }
        at += 1;
    }
    let mut at = 0;
    while at < secret.len() {
        if let Some(value) = store.get(&secret[at]) {
            learn(&mut secret, token_names(value));
        }
        at += 1;
    }
    let values: Vec<&str> = secret
        .iter()
        .filter_map(|token| store.get(token))
        .filter(|value| !value.is_empty())
        .collect();
    let mut shown = VariableStore::new();
    for token in &read {
        let held = scope_holding(store, token).and_then(Scope::parse);
        if let (Some(value), Some(scope)) = (store.get(token), held) {
            let value = if value.is_empty() {
                String::new()
            } else if secret.contains(token) || values.contains(&value) {
                MASKED_PASSWORD.to_owned()
            } else {
                shown_value(value)
            };
            shown.set(scope, token, value);
        }
    }
    shown
}

fn learn(known: &mut Vec<String>, tokens: Vec<String>) {
    for token in tokens {
        if !known.contains(&token) {
            known.push(token);
        }
    }
}

/// The tokens of `text` that stand for a password, or for a user and its password in one. With
/// `ports`, also those standing for a port that is no number.
fn secret_tokens(store: &VariableStore, text: &str, ports: bool) -> Vec<String> {
    let mut tokens = password_tokens(text);
    if ports {
        tokens.extend(
            port_tokens(text)
                .into_iter()
                .filter(|token| store.get(token).is_some_and(|value| !is_port(value))),
        );
    }
    if let Some(end) = text.rfind(LOGIN_END) {
        tokens.extend(token_names(&text[..end]).into_iter().filter(|token| {
            store
                .get(token)
                .is_some_and(|value| value.contains(PASSWORD_START) && !value.contains(SCHEME_END))
        }));
    }
    tokens
}

fn shown_value(value: &str) -> String {
    if !value.contains(LOGIN_END) && is_login(value) {
        return MASKED_PASSWORD.to_owned();
    }
    masked_login(value)
}

/// Whether `value` reads as `user:password` rather than as an address or a url.
fn is_login(value: &str) -> bool {
    let Some((_, last)) = value.rsplit_once(PASSWORD_START) else {
        return false;
    };
    let last = last.trim();
    !(last.is_empty()
        || last.bytes().all(|byte| byte.is_ascii_digit())
        || last.contains(TOKEN_OPEN)
        || value.contains(SCHEME_END)
        || value.trim_start().starts_with(IPV6_START)
        || Database::of_url(value).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(value: &str, texts: &[(&str, &str)]) -> Option<String> {
        let store = VariableStore::new().with_scope(Scope::Environment, [("x", value)]);
        let texts: Vec<(&str, String)> = texts
            .iter()
            .map(|(field, text)| (*field, (*text).to_owned()))
            .collect();
        shown_store(&store, &texts).get("x").map(str::to_owned)
    }

    #[test]
    fn given_a_value_that_is_no_secret_when_shown_then_it_stays_as_it_is() {
        for value in [
            "broker-1:9092,broker-2:9092",
            "[::1]:9092",
            "sqlite:./shop.db",
            "https://registry.example.com/apis",
            "host:{{port}}",
            "orders_app",
            "",
        ] {
            assert_eq!(shown(value, &[("url", "{{x}}")]).as_deref(), Some(value));
        }
    }

    #[test]
    fn given_a_value_holding_a_login_when_shown_then_its_password_does_not() {
        for (value, text) in [
            ("key:SECRET", "https://{{x}}@registry.example.com"),
            ("key:12345", "https://{{x}}@registry.example.com"),
            ("key:SECRET", "{{x}}"),
            ("SEC/ret", "https://key:{{x}}@registry.example.com"),
            ("SECRET", "postgres://app@db/shop?password={{x}}"),
        ] {
            assert_eq!(
                shown(value, &[("url", text)]).as_deref(),
                Some(MASKED_PASSWORD),
                "{value} in {text}"
            );
        }
        assert_eq!(
            shown("https://key:SEC/ret@registry", &[("url", "{{x}}")]).as_deref(),
            Some("https://key:•••••@registry")
        );
    }

    #[test]
    fn given_a_port_from_a_variable_when_shown_then_only_a_databases_that_is_no_number_is_masked() {
        for (value, field, text, expected) in [
            ("hunter2", "url", "mysql://app:{{x}}", MASKED_PASSWORD),
            ("3306", "url", "mysql://db:{{x}}/shop", "3306"),
            ("hunter2", "brokers", "broker-1:{{x}}", "hunter2"),
        ] {
            assert_eq!(
                shown(value, &[(field, text)]).as_deref(),
                Some(expected),
                "{value} in {text}"
            );
        }
    }

    #[test]
    fn given_one_variable_as_user_and_password_when_shown_then_neither_use_shows_it() {
        let texts = [("sasl.username", "{{x}}"), ("sasl.password", "{{x}}")];
        assert_eq!(shown("SECRET", &texts).as_deref(), Some(MASKED_PASSWORD));
    }

    #[test]
    fn given_a_password_behind_other_variables_when_shown_then_each_on_the_way_is_masked() {
        let store = VariableStore::new().with_scope(
            Scope::Environment,
            [
                ("outer", "{{inner}}"),
                ("inner", "SECRET"),
                ("same", "SECRET"),
            ],
        );
        let shown = shown_store(
            &store,
            &[
                ("connection", "{{same}}".to_owned()),
                ("sasl.password", "{{outer}}".to_owned()),
            ],
        );
        for token in ["outer", "inner", "same"] {
            assert_eq!(shown.get(token), Some(MASKED_PASSWORD), "{token}");
        }
    }
}
