//! The credentials of headers and of JSON in an answer (record 153): the name stays, the value is
//! masked. What finds them in a url and in a file is in `secrets`.

use protocol::history::{MASK, is_secret};
use serde_json::{Map, Value, json};

use super::known::Found;

/// A signature in a url's query lets anybody use the url. In a header or a body the word says less.
const SIGNATURE: &str = "signature";
const SHORT_SIGNATURE: &str = "sig";
/// Headers that carry a credential under a name of one word.
const PLAIN_HEADERS: [&str; 2] = ["authorization", "cookie"];
/// How long the name of a header may be in a text.
const NAME_BYTES: usize = 128;
/// What may stand before a `{{variable}}` in a header without being the credential.
pub(super) const AUTH_SCHEMES: [&str; 4] = ["bearer", "basic", "token", "apikey"];
/// How the names of fields with headers end, in any case: `headers`, `requestHeaders`, `HEADERS`.
const HEADER_FIELDS: [&str; 4] = ["headers", "header", "metadata", "trailers"];
/// Node's list of names and values in turn.
const RAW_HEADERS: &str = "rawHeaders";
const ROW_NAMES: [&str; 2] = ["key", "name"];
const ROW_VALUES: [&str; 2] = ["value", "values"];
/// A Kafka header's value, beside how it was read.
const PREVIEW_TEXT: &str = "text";
const HEADER_FLAG: &str = "-H";
/// How far the end of a `{{variable}}` is looked for.
const TEMPLATE_BYTES: usize = 1024;
/// Deeper JSON is not looked into, so that a body cannot use up the stack.
const MAX_DEPTH: usize = 64;

/// Names of headers, parameters and fields that hold one of the words and no credential, joined.
const HARMLESS: [&str; 13] = [
    "accesscontrolallowcredentials",
    "accesscontrolallowprivatenetwork",
    "accesscontrolrequestprivatenetwork",
    "maxtokens",
    "maxinputtokens",
    "maxoutputtokens",
    "maxcompletiontokens",
    "maxnewtokens",
    "pagetoken",
    "nextpagetoken",
    "prevpagetoken",
    "previouspagetoken",
    "isprivate",
];
const RATE_LIMIT: &str = "ratelimit";
/// All the words a header that counts a rate limit is made of, such as `x-ratelimit-remaining-tokens`.
const COUNTER_WORDS: [&str; 14] = [
    "x",
    "anthropic",
    RATE_LIMIT,
    "remaining",
    "limit",
    "reset",
    "input",
    "output",
    "requests",
    "tokens",
    "second",
    "minute",
    "hour",
    "day",
];

/// Whether a header or a field names a credential, as an agent is answered.
pub(super) fn is_hidden(name: &str) -> bool {
    is_hidden_variable(name) && !HARMLESS.contains(&joined(name).as_str()) && !is_counter(name)
}

/// The same for a variable, whose name anybody may choose: `is_secret`, however the words are joined.
/// `is_secret` itself also decides what the history file keeps.
pub(super) fn is_hidden_variable(name: &str) -> bool {
    is_secret(name) || is_secret(&joined(name))
}

fn is_counter(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    let mut words = name.split('-');
    name.contains(RATE_LIMIT) && words.all(|word| COUNTER_WORDS.contains(&word))
}

fn joined(name: &str) -> String {
    name.replace(['-', '_'], "").to_ascii_lowercase()
}

/// Whether a text that says `name: value` shows a header. A word such as `token` says too little.
fn is_header(name: &str) -> bool {
    PLAIN_HEADERS.iter().any(|plain| name.eq_ignore_ascii_case(plain)) || (name.contains('-') && is_hidden(name))
}

/// Whether the field `name` holds headers.
fn holds_headers(name: &str) -> bool {
    let name = name.as_bytes();
    HEADER_FIELDS.iter().any(|field| {
        name.len()
            .checked_sub(field.len())
            .is_some_and(|start| name[start..].eq_ignore_ascii_case(field.as_bytes()))
    })
}

/// The same for a parameter of a url.
pub(super) fn is_hidden_param(name: &str) -> bool {
    is_hidden(name) || name.eq_ignore_ascii_case(SHORT_SIGNATURE) || joined(name).ends_with(SIGNATURE)
}

/// The length of the `{{variable}}` that starts here.
pub(super) fn template(rest: &str) -> Option<usize> {
    let inner = &rest.as_bytes()[..rest.len().min(TEMPLATE_BYTES)];
    let close = inner
        .starts_with(b"{{")
        .then(|| inner.windows(2).position(|two| two == b"}}"));
    close.flatten().map(|at| at + 2)
}

/// Nothing to hide: empty, only `{{variables}}`, or masked already.
pub(super) fn is_open(value: &str) -> bool {
    let mut rest = value;
    while let Some(length) = template(rest) {
        rest = &rest[length..];
    }
    rest.chars().all(|c| MASK.contains(c))
}

/// [`is_open`] of a header's value: `Bearer {{token}}` shows no credential.
pub(super) fn is_open_header(value: &str) -> bool {
    let value = value.trim();
    let (scheme, rest) = value.split_once(' ').unwrap_or((value, ""));
    is_open(value) || (is_scheme(scheme) && is_open(rest.trim()))
}

fn is_scheme(word: &str) -> bool {
    AUTH_SCHEMES.iter().any(|known| word.eq_ignore_ascii_case(known))
}

/// Masks every string in the value of the credential `name`, and adds it to `found`.
fn hide(name: &str, value: &mut Value, found: &mut Vec<Found>) {
    match value {
        Value::String(text) if !is_open_header(text) => {
            found.push((name.to_owned(), std::mem::replace(text, MASK.to_owned())));
        }
        Value::Array(items) => items.iter_mut().for_each(|item| hide(name, item, found)),
        Value::Object(fields) => match fields.get_mut(PREVIEW_TEXT) {
            Some(text) => hide(name, text, found),
            None => fields.values_mut().for_each(|value| hide(name, value, found)),
        },
        _ => {}
    }
}

/// Masks the credentials of `value` when `field` holds headers: pairs, `{key, value}` rows, a map, or
/// names and values in turn. What it masked goes to `found`.
pub(super) fn mask_headers(field: &str, value: &mut Value, found: &mut Vec<Found>) {
    if !holds_headers(field) {
        return;
    }
    match value {
        Value::Array(items) if field.eq_ignore_ascii_case(RAW_HEADERS) => {
            for pair in items.as_chunks_mut::<2>().0 {
                if let Some(name) = pair[0].as_str().filter(|name| is_hidden(name)).map(str::to_owned) {
                    hide(&name, &mut pair[1], found);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                match item {
                    Value::Array(pair) if pair.len() == 2 => {
                        if let Some(name) = pair[0].as_str().filter(|name| is_hidden(name)).map(str::to_owned) {
                            hide(&name, &mut pair[1], found);
                        }
                    }
                    Value::Object(row) => {
                        let named = ROW_NAMES.iter().filter_map(|name| row.get(*name)?.as_str());
                        let Some(name) = named.filter(|name| is_hidden(name)).map(str::to_owned).next() else {
                            continue;
                        };
                        for field in ROW_VALUES {
                            if let Some(value) = row.get_mut(field) {
                                hide(&name, value, found);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        Value::Object(fields) => {
            for (name, value) in fields.iter_mut().filter(|(name, _)| is_hidden(name)) {
                hide(name, value, found);
            }
        }
        _ => {}
    }
}

/// Masks the headers of a curl, grpcurl or wscat command, in its words and in its line.
pub(super) fn mask_command(plan: &mut Map<String, Value>, found: &mut Vec<Found>) {
    let Some(Value::String(mut line)) = plan.get("command").cloned() else {
        return;
    };
    let Some(words) = plan.get_mut("words").and_then(Value::as_array_mut) else {
        return;
    };
    // As the line quotes a word.
    let quoted = |word: &str| word.replace('\'', "'\\''");
    for at in 1..words.len() {
        if words[at - 1] != HEADER_FLAG {
            continue;
        }
        let Some(word) = words[at].as_str().map(str::to_owned) else {
            continue;
        };
        let Some((name, value)) = word.split_once(':') else {
            continue;
        };
        if is_hidden(name.trim()) && !is_open_header(value) {
            let masked = format!("{name}: {MASK}");
            line = line.replace(&quoted(&word), &quoted(&masked));
            found.push((name.trim().to_owned(), value.trim().to_owned()));
            words[at] = json!(masked);
        }
    }
    plan.insert("command".to_owned(), json!(line));
}

/// Where the values of credentials are in the JSON of `text`, whole or cut short: under a name that
/// `hides` picks, in a `{key, value}` row or in a pair.
struct Json<'a> {
    text: &'a str,
    hides: fn(&str) -> bool,
    /// The outermost list is names and values in turn.
    in_turn: bool,
    out: Vec<(usize, usize)>,
}

impl Json<'_> {
    fn byte(&self, at: usize) -> Option<u8> {
        self.text.as_bytes().get(at).copied()
    }

    fn skip(&self, mut at: usize, what: &[u8]) -> usize {
        while self.byte(at).is_some_and(|byte| what.contains(&byte)) {
            at += 1;
        }
        at
    }

    /// The end of the string that opens at `at`: of its text, and of its quote.
    fn string(&self, at: usize) -> (usize, usize) {
        let mut end = at + 1;
        while let Some(byte) = self.byte(end) {
            match byte {
                b'"' => return (end, end + 1),
                b'\\' => end += 2,
                _ => end += 1,
            }
        }
        (self.text.len(), self.text.len())
    }

    /// Reads the value at `at`, adds the strings in it to `strings`, and answers where it ends.
    fn value(&mut self, at: usize, depth: usize, strings: &mut Vec<(usize, usize)>) -> usize {
        match self.byte(at) {
            Some(b'"') => {
                let (end, after) = self.string(at);
                strings.push((at + 1, end));
                after
            }
            Some(b'{') if depth < MAX_DEPTH => self.object(at + 1, depth, strings),
            Some(b'[') if depth < MAX_DEPTH => self.array(at + 1, depth, strings),
            _ => self.text[at..]
                .find([',', '}', ']', '{', '[', '"'])
                .map_or(self.text.len(), |end| at + end.max(1)),
        }
    }

    fn object(&mut self, mut at: usize, depth: usize, strings: &mut Vec<(usize, usize)>) -> usize {
        let mut secret_row = false;
        let mut row_value = Vec::new();
        loop {
            at = self.skip(at, b" \t\r\n,");
            match self.byte(at) {
                None => break,
                Some(b'}') => {
                    at += 1;
                    break;
                }
                Some(b'"') => {}
                Some(_) => {
                    // Not JSON; the brackets still say where it ends.
                    at = self.value(at, depth + 1, strings).max(at + 1);
                    continue;
                }
            }
            let (end, after) = self.string(at);
            let name = &self.text[at + 1..end];
            let colon = self.skip(after, b" \t\r\n");
            if self.byte(colon) != Some(b':') {
                at = after;
                continue;
            }
            let from = self.skip(colon + 1, b" \t\r\n");
            let mut held = Vec::new();
            at = self.value(from, depth + 1, &mut held).min(self.text.len());
            if (self.hides)(name) {
                self.out.extend(&held);
            }
            if ROW_NAMES.contains(&name) {
                secret_row |= held.iter().any(|(from, to)| (self.hides)(&self.text[*from..*to]));
            } else if ROW_VALUES.contains(&name) {
                row_value.clone_from(&held);
            }
            strings.append(&mut held);
        }
        if secret_row {
            self.out.extend(row_value);
        }
        at
    }

    fn array(&mut self, mut at: usize, depth: usize, strings: &mut Vec<(usize, usize)>) -> usize {
        let mut items: Vec<Vec<(usize, usize)>> = Vec::new();
        loop {
            at = self.skip(at, b" \t\r\n,");
            match self.byte(at) {
                None => break,
                Some(b']') => {
                    at += 1;
                    break;
                }
                Some(_) => {}
            }
            let mut held = Vec::new();
            at = self.value(at, depth + 1, &mut held).max(at + 1).min(self.text.len());
            items.push(held);
        }
        if depth == 0 && self.in_turn {
            for pair in items.as_chunks::<2>().0 {
                if let [(from, to)] = pair[0].as_slice()
                    && (self.hides)(&self.text[*from..*to])
                {
                    self.out.extend(&pair[1]);
                }
            }
        }
        // A list of its own is not a pair: `"headers": ["token", "id"]` names columns.
        if depth > 0
            && let [name, value] = items.as_slice()
            && let [(from, to)] = name.as_slice()
            && (self.hides)(&self.text[*from..*to])
        {
            self.out.extend(value);
        }
        strings.extend(items.into_iter().flatten());
        at
    }

    fn found(self) -> Vec<(usize, usize)> {
        let text = self.text;
        let shown = |(from, to): &(usize, usize)| is_open_header(&text[*from..*to]);
        self.out.into_iter().filter(|range| !shown(range)).collect()
    }
}

/// The credentials of the headers JSON in `text` holds, such as a server's echo of the request.
pub(super) fn in_json_headers(text: &str) -> Vec<(usize, usize)> {
    let mut json = Json {
        text,
        hides: is_hidden,
        in_turn: false,
        out: Vec::new(),
    };
    let ends = |at: usize, word: &str| {
        let start = at.checked_sub(word.len());
        start.is_some_and(|start| text.as_bytes()[start..at].eq_ignore_ascii_case(word.as_bytes()))
    };
    let mut from = 0;
    while let Some(at) = text[from..].find('"').map(|at| from + at) {
        from = at + 1;
        if !HEADER_FIELDS.iter().any(|field| ends(at, field)) {
            continue;
        }
        let colon = json.skip(from, b" \t\r\n");
        if json.byte(colon) == Some(b':') {
            let value = json.skip(colon + 1, b" \t\r\n");
            if matches!(json.byte(value), Some(b'{' | b'[')) {
                json.in_turn = ends(at, RAW_HEADERS);
                // Headers inside these were looked at with them.
                let end = json.value(value, 0, &mut Vec::new());
                from = end.clamp(value + 1, text.len());
            }
        }
    }
    json.found()
}

/// The quote that opens at the start of `rest`, with the `\` JSON in JSON writes before it.
fn quote(rest: &str) -> Option<&str> {
    let slashes = rest.len() - rest.trim_start_matches('\\').len();
    rest[slashes..].starts_with(['"', '\'', '`']).then(|| &rest[..=slashes])
}

/// Where the text that `quote` opened before `rest` ends.
fn quoted_end(rest: &str, quote: &str) -> usize {
    let mut at = 0;
    while at < rest.len() {
        if rest[at..].starts_with(quote) {
            return at;
        }
        at += match rest.as_bytes()[at] {
            b'\\' => 1 + rest[at + 1..].chars().next().map_or(0, char::len_utf8),
            _ => rest[at..].chars().next().map_or(1, char::len_utf8),
        };
    }
    rest.len()
}

/// The values of headers a text names, whatever is around them: `Authorization: Bearer …` in a log or a
/// raw request, `authorization: '…'` in a failed test, `"authorization":"…"` in JSON under any field.
pub(super) fn in_lines(text: &str) -> Vec<(usize, usize)> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    // Whether a `"` of this line is open.
    let mut inside = false;
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'\n' => inside = false,
            b'\\' if bytes.get(at + 1) == Some(&b'"') => at += 1,
            b'"' => inside = !inside,
            b':' => {
                if let Some((quoted, start)) = header_before(text, at) {
                    let found = header_values(text, start, at + 1, quoted, inside);
                    out.extend(
                        found
                            .into_iter()
                            .filter(|(from, to)| !is_open_header(&text[*from..*to])),
                    );
                }
            }
            _ => {}
        }
        at += 1;
    }
    out
}

/// Whether a header's name ends at the colon `at`: whether it is quoted, and where it starts.
fn header_before(text: &str, at: usize) -> Option<(bool, usize)> {
    let bare = text[..at].trim_end_matches(['"', '\'']);
    let bare = if bare.len() < at {
        bare.trim_end_matches('\\')
    } else {
        bare
    };
    let is_name = |byte: &&u8| byte.is_ascii_alphanumeric() || **byte == b'-' || **byte == b'_';
    let length = bare
        .bytes()
        .rev()
        .take(NAME_BYTES)
        .take_while(|byte| is_name(&byte))
        .count();
    let start = bare.len() - length;
    is_header(&bare[start..]).then_some((bare.len() < at, start))
}

/// The values after the colon that ends before `from`, of the header whose name starts at `start`.
fn header_values(text: &str, start: usize, from: usize, quoted: bool, inside: bool) -> Vec<(usize, usize)> {
    let blank = |at: usize| at + text[at..].len() - text[at..].trim_start_matches([' ', '\t']).len();
    let mut at = blank(from);
    let listed = text[at..].starts_with('[');
    if listed {
        at = blank(at + 1);
    }
    let mut out = Vec::new();
    // A quote that closes the string the name is in starts no value: `"Authorization: " + token`.
    let before = text[..start].chars().next_back();
    let closes = |quote: &str| !quoted && (before == quote.chars().next() || (inside && quote == "\""));
    while let Some(quote) = quote(&text[at..]).filter(|quote| !closes(quote)) {
        let value = at + quote.len();
        let end = value + quoted_end(&text[value..], quote);
        // `${token}` is code.
        if !(quote == "`" && text[value..end].contains("${")) {
            out.push((value, end));
        }
        at = blank((end + quote.len()).min(text.len()));
        if !listed || !text[at..].starts_with(',') {
            break;
        }
        at = blank(at + 1);
    }
    // What a quoted name has without quotes is a number or a word of JSON.
    if !out.is_empty() || quoted || listed {
        return out;
    }
    let around = before.filter(|c| matches!(c, '\'' | '`')).or(inside.then_some('"'));
    let rest = &text[at..];
    let mut end = rest.find(['\n', '\r']).unwrap_or(rest.len());
    end = ["\\n", "\\r"]
        .iter()
        .filter_map(|mark| rest[..end].find(mark))
        .fold(end, usize::min);
    if let Some(around) = around {
        end = rest[..end].find(around).unwrap_or(end);
    }
    let value = rest[..end].trim_end();
    let is_code =
        value.ends_with([',', ';', '(', '{', '[', ')', '+', '}']) || ["true", "false", "null"].contains(&value);
    let has_scheme = value.split_once(' ').is_some_and(|(scheme, _)| is_scheme(scheme));
    if !is_code || has_scheme {
        out.push((at, at + value.len()));
    }
    out
}

/// The credentials of any JSON in `text`, as a script prints headers, parameters or an object.
pub(super) fn in_json(text: &str) -> Vec<(usize, usize)> {
    let mut json = Json {
        text,
        hides: is_hidden_param,
        in_turn: false,
        out: Vec::new(),
    };
    let mut from = 0;
    while let Some(at) = text[from..].find(['{', '[']) {
        from = json
            .value(from + at, 0, &mut Vec::new())
            .max(from + at + 1)
            .min(text.len());
    }
    json.found()
}

#[cfg(test)]
mod tests {
    use super::{in_lines, is_hidden, is_hidden_param, is_hidden_variable};

    #[test]
    fn given_a_name_when_asked_then_hyphens_and_underscores_do_not_decide() {
        for name in [
            "api-key",
            "API_KEY",
            "apiKey",
            "X-Api-Key",
            "Set-Cookie",
            "Proxy-Authorization",
            "pass-word",
        ] {
            assert!(is_hidden(name), "{name}");
        }
        for name in ["sig", "Signature", "X-Signature", "code", "x-trace", "key", "design"] {
            assert!(!is_hidden(name), "{name}");
        }
        assert!(is_hidden_param("sig") && is_hidden_param("Signature") && is_hidden_param("api-key"));
        assert!(is_hidden_param("X-Amz-Signature") && is_hidden_param("x-goog-signature"));
        for name in [
            "Access-Control-Allow-Credentials",
            "x-ratelimit-remaining-tokens",
            "anthropic-ratelimit-tokens-remaining",
            "max_tokens",
            "maxOutputTokens",
            "pageToken",
            "next_page_token",
            "is_private",
        ] {
            assert!(!is_hidden(name) && !is_hidden_param(name), "{name}");
        }
        for name in [
            "RATELIMIT_SECRET",
            "UPSTASH_RATELIMIT_TOKEN",
            "x-ratelimit-api-key",
            "ratelimit-token",
            "FB_PAGE_TOKEN",
            "max_secret_tokens",
            "Access-Control-Token",
        ] {
            assert!(is_hidden(name) && is_hidden_param(name), "{name}");
        }
        // Whoever named a variable meant something else by it than a protocol does.
        assert!(is_hidden_variable("PAGE_TOKEN") && is_hidden_variable("max_tokens"));
        assert!(!is_hidden_param("design") && !is_hidden_param("signature_version") && !is_hidden_param("code"));
    }

    #[test]
    fn given_a_header_in_a_text_when_read_then_its_value_is_found_and_code_is_not() {
        let shown = |text: &str| {
            let mut out = text.to_owned();
            for (from, to) in in_lines(text).into_iter().rev() {
                out.replace_range(from..to, "*");
            }
            out
        };
        for (text, masked) in [
            ("Authorization: Bearer a b\r\nHost: c", "Authorization: *\r\nHost: c"),
            ("curl -H 'X-Api-Key: a b' -v", "curl -H 'X-Api-Key: *' -v"),
            (r#"{"line":"Cookie: a=b","n":1}"#, r#"{"line":"Cookie: *","n":1}"#),
            ("{ authorization: 'Bearer a', n: 1 }", "{ authorization: '*', n: 1 }"),
            ("{ 'x-api-key': 'a' }", "{ 'x-api-key': '*' }"),
            (r#"{"authorization":"a\"b","n":1}"#, r#"{"authorization":"*","n":1}"#),
            (
                r#"{\"authorization\":\"a\",\"n\":1}"#,
                r#"{\"authorization\":\"*\",\"n\":1}"#,
            ),
            (r#"{"set-cookie":["a","b"],"n":1}"#, r#"{"set-cookie":["*","*"],"n":1}"#),
            (r#"{"authorization":"cut sho"#, r#"{"authorization":"*"#),
            // Nothing to hide.
            (
                r#"log("Authorization: " + token);"#,
                r#"log("Authorization: " + token);"#,
            ),
            ("{ authorization: token, n: 1 },", "{ authorization: token, n: 1 },"),
            ("authorization: `Bearer ${token}`", "authorization: `Bearer ${token}`"),
            ("Authorization: Bearer {{token}}", "Authorization: Bearer {{token}}"),
            (r#"{"x-api-key":12,"n":"a"}"#, r#"{"x-api-key":12,"n":"a"}"#),
            ("token: abc", "token: abc"),
            (
                "Access-Control-Allow-Credentials: true",
                "Access-Control-Allow-Credentials: true",
            ),
        ] {
            assert_eq!(shown(text), masked);
        }
    }
}
