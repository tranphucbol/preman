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

#[cfg(test)]
mod tests {
    use preman_sql_url::masked;

    #[test]
    fn given_a_password_anywhere_in_a_url_when_masked_then_it_does_not_show() {
        for (url, shown) in [
            (
                "mysql://app:s3cret@db:3306/x",
                "mysql://app:•••••@db:3306/x",
            ),
            (
                "mysql://app:s3{{pw}}@db:3306/x",
                "mysql://app:•••••@db:3306/x",
            ),
            (
                "postgres://db:5432/x?user=app&password=s3cret",
                "postgres://db:5432/x?user=app&password=•••••",
            ),
            ("app:s3cret@db", "app:•••••@db"),
            ("s3cret@db", "•••••@db"),
        ] {
            assert_eq!(masked(url), shown, "{url}");
        }
    }

    #[test]
    fn given_no_password_written_out_when_masked_then_the_url_shows_as_written() {
        for url in [
            "{{mysqlUrl}}",
            "mysql://app:{{ordersPw}}@db:3306/x",
            "postgres://db:5432/x?password={{pw}}&sslmode=disable",
            "sqlite:shop.db",
        ] {
            assert_eq!(masked(url), url);
        }
    }
}
