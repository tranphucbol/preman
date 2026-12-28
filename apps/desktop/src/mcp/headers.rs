//! The credentials of headers and of JSON in an answer (record 153): the name stays, the value is
//! masked. What finds them in a url and in a file is in `secrets`.

use protocol::history::{MASK, is_secret};
use serde_json::{Map, Value, json};

/// A signature in a url's query lets anybody use the url. In a header or a body the word says less.
const SIGNATURES: [&str; 2] = ["sig", "signature"];
/// What may stand before a `{{variable}}` in a header without being the credential.
const AUTH_SCHEMES: [&str; 4] = ["bearer", "basic", "token", "apikey"];
/// Fields of an answer that hold `[name, value]` pairs.
const PAIR_FIELDS: [&str; 2] = ["metadata", "trailers"];
/// How the names of fields with headers end: `headers`, `requestHeaders`.
const HEADERS_END: &str = "eaders";
const ROW_NAMES: [&str; 2] = ["key", "name"];
const ROW_VALUE: &str = "value";
const HEADER_FLAG: &str = "-H";
/// How far the end of a `{{variable}}` is looked for.
const TEMPLATE_BYTES: usize = 1024;
/// Deeper JSON is not looked into, so that a body cannot use up the stack.
const MAX_DEPTH: usize = 64;

/// Whether a header, a variable or a field names a credential, as an agent is answered: `is_secret`,
/// however the words are joined. `is_secret` itself also decides what the history file keeps.
pub(super) fn is_hidden(name: &str) -> bool {
    is_secret(name) || is_secret(&name.replace(['-', '_'], ""))
}

/// The same for a parameter of a url.
pub(super) fn is_hidden_param(name: &str) -> bool {
    is_hidden(name) || SIGNATURES.iter().any(|word| name.eq_ignore_ascii_case(word))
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
    let words = value.trim().split_once(' ');
    is_open(value.trim())
        || words.is_some_and(|(scheme, rest)| {
            AUTH_SCHEMES.iter().any(|known| scheme.eq_ignore_ascii_case(known)) && is_open(rest.trim())
        })
}

/// Masks every string in the value of a credential.
fn hide(value: &mut Value) {
    match value {
        Value::String(text) if !is_open_header(text) => MASK.clone_into(text),
        Value::Array(items) => items.iter_mut().for_each(hide),
        Value::Object(fields) => fields.values_mut().for_each(hide),
        _ => {}
    }
}

/// Masks the credentials of `value` when `field` holds headers: pairs, `{key, value}` rows or a map.
pub(super) fn mask_headers(field: &str, value: &mut Value) {
    let headers = field.ends_with(HEADERS_END);
    if !headers && !PAIR_FIELDS.contains(&field) {
        return;
    }
    match value {
        Value::Array(items) => {
            for item in items {
                match item {
                    Value::Array(pair) if pair.len() == 2 => {
                        if pair[0].as_str().is_some_and(is_hidden) {
                            hide(&mut pair[1]);
                        }
                    }
                    Value::Object(row) if headers => {
                        let named = ROW_NAMES.iter().filter_map(|name| row.get(*name));
                        if named.filter_map(Value::as_str).any(is_hidden)
                            && let Some(value) = row.get_mut(ROW_VALUE)
                        {
                            hide(value);
                        }
                    }
                    _ => {}
                }
            }
        }
        Value::Object(fields) if headers => {
            for (name, value) in fields {
                if is_hidden(name) {
                    hide(value);
                }
            }
        }
        _ => {}
    }
}

/// Masks the headers of a curl or grpcurl command, in its words and in its line.
pub(super) fn mask_command(plan: &mut Map<String, Value>) {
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
            } else if name == ROW_VALUE {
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
        out: Vec::new(),
    };
    let mut from = 0;
    while let Some(at) = text[from..].find("eaders\"") {
        from += at + HEADERS_END.len() + 1;
        let colon = json.skip(from, b" \t\r\n");
        if json.byte(colon) == Some(b':') {
            let value = json.skip(colon + 1, b" \t\r\n");
            if matches!(json.byte(value), Some(b'{' | b'[')) {
                // Headers inside these were looked at with them.
                let end = json.value(value, 0, &mut Vec::new());
                from = end.clamp(value + 1, text.len());
            }
        }
    }
    json.found()
}

/// The credentials of any JSON in `text`, as a script prints headers, parameters or an object.
pub(super) fn in_json(text: &str) -> Vec<(usize, usize)> {
    let mut json = Json {
        text,
        hides: is_hidden_param,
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
    use super::{is_hidden, is_hidden_param};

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
        assert!(!is_hidden_param("design") && !is_hidden_param("signature_version") && !is_hidden_param("code"));
    }
}
