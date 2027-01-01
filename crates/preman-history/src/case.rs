//! Which test case a run is for and what its answer should be (record 156): the name and the
//! expected values a run states before it sends, and the comparison with the response kept.

use std::ops::Range;

use serde::de::IgnoredAny;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use preman_runner::wire::{Status, UnsetFields};

/// The longest case name, in characters. A longer one is refused rather than cut: two cases cut
/// to the same name would be one.
pub const CASE_NAME_LIMIT: usize = 60;
/// The field that stands for the HTTP or gRPC status; every other one is a path in the body.
pub const STATUS_FIELD: &str = "@status";
/// Parts two expected values in one text.
const EXPECT_SEPARATOR: char = ';';
/// Any index or map key in the paths of [`UnsetFields`].
const ANY_STEP: &str = "*";
/// The most of a value found in a response that is kept with its check, in characters.
const GOT_LIMIT: usize = 200;

const STOPPED_NOTE: &str = "The run stopped before its last request.";
const NO_RESPONSE_NOTE: &str = "No response came back.";
const NO_BODY_NOTE: &str = "The response had no body.";
const NOT_JSON_NOTE: &str = "The response body is not JSON.";
const CUT_NOTE: &str = "The response body was kept cut, so it was not checked.";

/// What a request says of its case.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CaseResult {
    /// The run named no expected value, or its response could not be compared.
    #[default]
    Unchecked,
    /// Sent on the way to the request that was checked.
    Step,
    Passed,
    Failed,
}

/// A row's case: its name and what the row says of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RowCase {
    pub name: String,
    #[serde(default)]
    pub result: CaseResult,
}

/// One expected value beside what the response had.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaseCheck {
    pub field: String,
    pub expected: String,
    /// `None` when the response had no such field, or was not compared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub got: Option<String>,
    pub ok: bool,
    /// `got` is the default of a field the gRPC response left out.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unset: bool,
}

/// Why a case cannot be taken as it was given; the run that gave it sends nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaseError {
    pub message: String,
    /// What to do about it.
    pub hint: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Expected {
    field: String,
    path: Vec<Step>,
    value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Step {
    Key(String),
    Index(usize),
}

/// The case a run is for, as it said before sending.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaseSpec {
    name: String,
    expected: Vec<Expected>,
}

impl CaseSpec {
    /// The case `name` with its `expect`ed values, each `field=value`; `None` when neither is
    /// given.
    pub fn new(name: Option<&str>, expect: &[String]) -> Result<Option<Self>, CaseError> {
        let name = name
            .unwrap_or_default()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let expect: Vec<&str> = expect
            .iter()
            .map(|expected| expected.trim())
            .filter(|expected| !expected.is_empty())
            .collect();
        if name.is_empty() {
            return if expect.is_empty() {
                Ok(None)
            } else {
                Err(CaseError {
                    message: "an expected value needs the name of its test case".to_owned(),
                    hint: "name the case too, or leave the expected value out".to_owned(),
                })
            };
        }
        let length = name.chars().count();
        if length > CASE_NAME_LIMIT {
            return Err(CaseError {
                message: format!(
                    "the test case name has {length} characters; at most {CASE_NAME_LIMIT} fit"
                ),
                hint: "say only what sets this case apart, such as \"amount as a string\""
                    .to_owned(),
            });
        }
        let expected = expect
            .into_iter()
            .map(parse_expected)
            .collect::<Result<_, _>>()?;
        Ok(Some(Self { name, expected }))
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Whether there is anything to compare once the run ended.
    pub fn is_checked(&self) -> bool {
        !self.expected.is_empty()
    }

    /// The case by its name alone: a flow's requests are tagged, never checked.
    #[must_use]
    pub fn unchecked(&self) -> Self {
        Self {
            name: self.name.clone(),
            expected: Vec::new(),
        }
    }

    /// Compares the run's last answer with what was expected; all of it must match.
    pub fn judge(&self, answer: &Answer<'_>) -> Judged {
        if answer.stopped {
            return self.uncompared(CaseResult::Failed, STOPPED_NOTE);
        }
        if answer.status.is_none() && answer.body.is_none() {
            return self.uncompared(CaseResult::Failed, NO_RESPONSE_NOTE);
        }
        let asks_body = self.expected.iter().any(|one| one.field != STATUS_FIELD);
        let (body, note) = match answer.body {
            _ if !asks_body => (None, None),
            None => (None, Some(NO_BODY_NOTE)),
            Some(_) if answer.cut => (None, Some(CUT_NOTE)),
            Some(bytes) => match serde_json::from_slice::<Value>(bytes) {
                Ok(body) => (Some(body), None),
                Err(_) => (None, Some(NOT_JSON_NOTE)),
            },
        };
        let status = answer.status.map(ToString::to_string);
        let checks: Vec<CaseCheck> = self
            .expected
            .iter()
            .map(|one| {
                let mut unset = false;
                let (got, ok) = if one.field == STATUS_FIELD {
                    let ok = status
                        .as_ref()
                        .is_some_and(|status| status.eq_ignore_ascii_case(unquoted(&one.value)));
                    (status.clone(), ok)
                } else {
                    let found = body.as_ref().and_then(|body| {
                        find(body, &one.path).or_else(|| {
                            let default = unset_default(answer.unset?, body, &one.path);
                            unset = default.is_some();
                            default
                        })
                    });
                    let ok = found.is_some_and(|found| matches(&one.value, found));
                    (found.map(text), ok)
                };
                CaseCheck {
                    field: one.field.clone(),
                    expected: one.value.clone(),
                    got: got.map(|got| clipped(&got)),
                    ok,
                    unset,
                }
            })
            .collect();
        // A cut body says nothing, but a status that is wrong is wrong whatever the body holds.
        let wrong = checks
            .iter()
            .any(|check| !check.ok && !(answer.cut && check.field != STATUS_FIELD));
        let result = if wrong {
            CaseResult::Failed
        } else if checks.iter().all(|check| check.ok) {
            CaseResult::Passed
        } else {
            CaseResult::Unchecked
        };
        Judged {
            result,
            checks,
            note: note.map(str::to_owned),
        }
    }

    fn uncompared(&self, result: CaseResult, note: &str) -> Judged {
        Judged {
            result,
            checks: self
                .expected
                .iter()
                .map(|one| CaseCheck {
                    field: one.field.clone(),
                    expected: one.value.clone(),
                    got: None,
                    ok: false,
                    unset: false,
                })
                .collect(),
            note: Some(note.to_owned()),
        }
    }
}

/// The last response of a run, as it was kept.
#[derive(Debug, Clone, Copy, Default)]
pub struct Answer<'a> {
    pub status: Option<&'a Status>,
    pub body: Option<&'a [u8]>,
    /// `body` is only the start of what came back.
    pub cut: bool,
    /// What a gRPC body left out because it holds its default.
    pub unset: Option<&'a UnsetFields>,
    /// The run ended before the last request it was to send.
    pub stopped: bool,
}

/// How a case came out, as it is kept with the request that was checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Judged {
    pub result: CaseResult,
    pub checks: Vec<CaseCheck>,
    /// Why nothing could be compared, when it could not.
    pub note: Option<String>,
}

/// The expected values in one text, parted by `;` outside double quotes.
pub fn split_expect(text: &str) -> Vec<String> {
    let mut parts = vec![String::new()];
    let (mut quoted, mut escaped) = (false, false);
    for char in text.chars() {
        if char == EXPECT_SEPARATOR && !quoted {
            parts.push(String::new());
            continue;
        }
        if char == '"' && !escaped {
            quoted = !quoted;
        }
        escaped = quoted && char == '\\' && !escaped;
        if let Some(part) = parts.last_mut() {
            part.push(char);
        }
    }
    parts.retain(|part| !part.trim().is_empty());
    parts
}

fn parse_expected(text: &str) -> Result<Expected, CaseError> {
    let wrong = || CaseError {
        message: format!("the expected value \"{text}\" is not field=value"),
        hint: format!(
            "write a path in the JSON body, such as data.items[0].id=42, or {STATUS_FIELD}=200"
        ),
    };
    let (field, value) = text.split_once('=').ok_or_else(wrong)?;
    let field = field.trim();
    let path = if field == STATUS_FIELD {
        Vec::new()
    } else {
        parse_path(field).ok_or_else(wrong)?
    };
    Ok(Expected {
        field: field.to_owned(),
        path,
        value: value.trim().to_owned(),
    })
}

/// `data.items[0].id`, or `[0].id` when the body is an array.
fn parse_path(field: &str) -> Option<Vec<Step>> {
    if field.is_empty() || field.starts_with('@') {
        return None;
    }
    let mut path = Vec::new();
    for (at, part) in field.split('.').enumerate() {
        let (key, mut rest) = part.split_at(part.find('[').unwrap_or(part.len()));
        if !key.is_empty() {
            path.push(Step::Key(key.to_owned()));
        } else if at > 0 || rest.is_empty() {
            return None;
        }
        while !rest.is_empty() {
            let (index, after) = rest.strip_prefix('[')?.split_once(']')?;
            path.push(Step::Index(index.parse().ok()?));
            rest = after;
        }
    }
    Some(path)
}

fn find<'a>(body: &'a Value, path: &[Step]) -> Option<&'a Value> {
    path.iter().try_fold(body, |value, step| match step {
        Step::Key(key) => value.get(key),
        Step::Index(index) => value.get(index),
    })
}

/// The default of a field that gRPC left out of `body`: its message came back without it, and
/// its type says it holds its default. A name the type does not have has none.
fn unset_default<'a>(unset: &'a UnsetFields, body: &Value, path: &[Step]) -> Option<&'a Value> {
    let (Step::Key(name), parents) = path.split_last()? else {
        return None;
    };
    if find(body, parents)?.as_object()?.contains_key(name) {
        return None;
    }
    unset
        .iter()
        .find(|(at, _)| stands_at(at, parents))
        .and_then(|(_, fields)| fields.get(name))
}

/// Whether `pattern`, a path of [`UnsetFields`], is the place `path` leads to.
fn stands_at(pattern: &str, path: &[Step]) -> bool {
    let parts: Vec<&str> = pattern.split('.').filter(|part| !part.is_empty()).collect();
    parts.len() == path.len()
        && parts.iter().zip(path).all(|(part, step)| match step {
            Step::Key(key) => *part == ANY_STEP || part == key,
            Step::Index(_) => *part == ANY_STEP,
        })
}

/// Where the value a check read stands in `body`, in bytes, so a window can show it. `None` for a
/// field that is not in the body, as the status is not.
pub fn field_range(body: &str, field: &str) -> Option<Range<usize>> {
    let mut at = skip_space(body, 0);
    for step in parse_path(field)? {
        at = match step {
            Step::Key(key) => key_value(body, at, &key)?,
            Step::Index(index) => element(body, at, index)?,
        };
    }
    Some(at..value_end(body, at)?)
}

fn skip_space(body: &str, from: usize) -> usize {
    let rest = &body.as_bytes()[from..];
    from + rest
        .iter()
        .take_while(|byte| byte.is_ascii_whitespace())
        .count()
}

/// The place after the JSON value that starts at `from`.
fn value_end(body: &str, from: usize) -> Option<usize> {
    let mut values = serde_json::Deserializer::from_str(&body[from..]).into_iter::<IgnoredAny>();
    values.next()?.ok()?;
    Some(from + values.byte_offset())
}

/// The place after `mark`, when it is what stands at `at`.
fn after(body: &str, at: usize, mark: u8) -> Option<usize> {
    (body.as_bytes().get(at) == Some(&mark)).then(|| skip_space(body, at + 1))
}

/// Where the value of `key` starts in the object at `at`; of two the last, as JSON reads them.
fn key_value(body: &str, at: usize, key: &str) -> Option<usize> {
    let mut at = after(body, at, b'{')?;
    let mut found = None;
    while body.as_bytes().get(at) == Some(&b'"') {
        let end = value_end(body, at)?;
        let name: String = serde_json::from_str(&body[at..end]).ok()?;
        let value = after(body, skip_space(body, end), b':')?;
        if name == key {
            found = Some(value);
        }
        let Some(next) = after(body, skip_space(body, value_end(body, value)?), b',') else {
            break;
        };
        at = next;
    }
    found
}

/// Where the element at `index` starts in the array at `at`.
fn element(body: &str, at: usize, index: usize) -> Option<usize> {
    let mut at = after(body, at, b'[')?;
    for _ in 0..index {
        at = after(body, skip_space(body, value_end(body, at)?), b',')?;
    }
    Some(at)
}

fn quoted(expected: &str) -> Option<String> {
    expected
        .starts_with('"')
        .then(|| serde_json::from_str(expected).ok())
        .flatten()
}

fn unquoted(expected: &str) -> &str {
    expected
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .unwrap_or(expected)
}

fn matches(expected: &str, found: &Value) -> bool {
    match (quoted(expected), found) {
        (Some(expected), Value::String(found)) => expected == *found,
        (Some(_), _) => false,
        (None, Value::String(found)) => expected == found,
        // As JSON too, so `1.50` is `1.5` and an object's spacing does not matter.
        (None, found) => {
            expected == text(found)
                || serde_json::from_str::<Value>(expected).is_ok_and(|expected| expected == *found)
        }
    }
}

fn text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

fn clipped(text: &str) -> String {
    match text.char_indices().nth(GOT_LIMIT) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(expect: &[&str]) -> CaseSpec {
        let expect: Vec<String> = expect.iter().map(|one| (*one).to_owned()).collect();
        CaseSpec::new(Some("amount as a string"), &expect)
            .unwrap()
            .unwrap()
    }

    fn judged(expect: &[&str], body: &str) -> Judged {
        spec(expect).judge(&Answer {
            status: Some(&Status::Code(200)),
            body: Some(body.as_bytes()),
            ..Answer::default()
        })
    }

    #[test]
    fn given_a_field_when_located_then_the_range_is_its_value_in_the_body() {
        let body = r#" { "a" : "x,}", "items": [ {"id": 1}, {"id" : 22 , "tên": null} ], "id": 3, "id": 4 }"#;
        let at = |field| field_range(body, field).map(|range| &body[range]);
        assert_eq!(at("a"), Some(r#""x,}""#));
        assert_eq!(at("items[1].id"), Some("22"));
        assert_eq!(at("items[1].tên"), Some("null"));
        assert_eq!(at("items[0]"), Some(r#"{"id": 1}"#));
        assert_eq!(at("id"), Some("4"));
        for missing in ["items[2].id", "a.b", "b", STATUS_FIELD] {
            assert_eq!(at(missing), None, "{missing}");
        }
        assert_eq!(field_range("not json", "a"), None);
    }

    #[test]
    fn given_no_name_and_no_expected_value_when_read_then_there_is_no_case() {
        assert_eq!(CaseSpec::new(None, &[]), Ok(None));
        assert_eq!(CaseSpec::new(Some("  "), &[" ".to_owned()]), Ok(None));
    }

    #[test]
    fn given_an_expected_value_without_a_name_when_read_then_it_is_refused() {
        assert!(CaseSpec::new(None, &["code=1".to_owned()]).is_err());
    }

    #[test]
    fn given_a_name_at_the_limit_when_read_then_it_is_kept_and_one_more_character_is_refused() {
        let longest = "é".repeat(CASE_NAME_LIMIT);
        let case = CaseSpec::new(Some(&longest), &[]).unwrap().unwrap();
        assert_eq!(case.name(), longest);
        let error = CaseSpec::new(Some(&format!("{longest}é")), &[]).unwrap_err();
        assert!(error.message.contains("61 characters"), "{}", error.message);
    }

    #[test]
    fn given_a_name_with_line_breaks_when_read_then_its_white_space_is_collapsed() {
        let case = CaseSpec::new(Some(" wrong\n  MAC "), &[]).unwrap().unwrap();
        assert_eq!(case.name(), "wrong MAC");
    }

    #[test]
    fn given_a_text_that_is_not_field_and_value_when_read_then_it_is_refused() {
        for wrong in [
            "code", "=1", "a..b=1", "a[x]=1", "a[0=1", "@body=1", "a.[0]=1",
        ] {
            assert!(
                CaseSpec::new(Some("case"), &[wrong.to_owned()]).is_err(),
                "{wrong}"
            );
        }
    }

    #[test]
    fn given_several_expected_values_in_one_text_when_split_then_quotes_keep_a_semicolon() {
        assert_eq!(
            split_expect(r#"code=1; message="a;\"b" ;;@status=200"#),
            ["code=1", r#" message="a;\"b" "#, "@status=200"]
        );
    }

    #[test]
    fn given_matching_values_when_judged_then_the_case_passed() {
        let body = r#"{"code":-401,"message":"bad = value","data":{"items":[{"id":"7"}],"none":null,"rate":1.5}}"#;
        let judged = judged(
            &[
                "code=-401",
                "message=bad = value",
                "data.items[0].id=7",
                "data.items[0].id=\"7\"",
                "data.none=null",
                "data.rate=1.50",
                "data.items=[ {\"id\": \"7\"} ]",
                "@status=200",
            ],
            body,
        );
        assert_eq!(judged.result, CaseResult::Passed, "{judged:?}");
        assert_eq!(judged.note, None);
    }

    #[test]
    fn given_one_value_that_differs_when_judged_then_the_case_failed_and_says_what_it_got() {
        let judged = judged(&["@status=200", "code=1"], r#"{"code":-402}"#);
        assert_eq!(judged.result, CaseResult::Failed);
        assert!(judged.checks[0].ok);
        assert_eq!(judged.checks[1].got.as_deref(), Some("-402"));
        assert!(!judged.checks[1].ok);
    }

    #[test]
    fn given_a_quoted_value_when_the_field_is_a_number_then_the_case_failed() {
        assert_eq!(
            judged(&["code=\"1\""], r#"{"code":1}"#).result,
            CaseResult::Failed
        );
    }

    #[test]
    fn given_a_long_number_when_one_digit_differs_then_the_case_failed() {
        let body = r#"{"id":9007199254740993}"#;
        assert_eq!(
            judged(&["id=9007199254740993"], body).result,
            CaseResult::Passed
        );
        assert_eq!(
            judged(&["id=9007199254740992"], body).result,
            CaseResult::Failed
        );
    }

    #[test]
    fn given_a_missing_field_when_judged_then_the_case_failed_with_nothing_got() {
        let judged = judged(&["data.id=1"], r#"{"code":1}"#);
        assert_eq!(judged.result, CaseResult::Failed);
        assert_eq!(judged.checks[0].got, None);
    }

    #[test]
    fn given_a_field_grpc_left_out_when_judged_then_its_default_is_what_it_got() {
        let unset: UnsetFields = serde_json::from_value(serde_json::json!({
            "": {"can_bypass": false, "items": []},
            "items.*": {"count": 0, "state": "UNKNOWN"},
            "labels.*": {"text": ""},
        }))
        .unwrap();
        let judged = |expect: &str| {
            spec(&[expect]).judge(&Answer {
                body: Some(
                    br#"{"items":[{"count":3},{"state":"DONE"}],"labels":{"a":{}},"error":"x"}"#,
                ),
                unset: Some(&unset),
                ..Answer::default()
            })
        };
        for left_out in [
            "can_bypass=false",
            "items[0].state=UNKNOWN",
            "items[1].count=0",
            "labels.a.text=\"\"",
        ] {
            let judged = judged(left_out);
            assert_eq!(judged.result, CaseResult::Passed, "{left_out}");
            assert!(judged.checks[0].unset, "{left_out}");
        }
        let differs = judged("can_bypass=true");
        assert_eq!(differs.result, CaseResult::Failed);
        assert_eq!(differs.checks[0].got.as_deref(), Some("false"));
        let sent = judged("items[0].count=3");
        assert_eq!(sent.result, CaseResult::Passed);
        assert!(!sent.checks[0].unset);
        for absent in [
            "can_bypas=false",
            "items[2].count=0",
            "labels.b.text=",
            "error.can_bypass=false",
            "data.can_bypass=false",
        ] {
            let judged = judged(absent);
            assert_eq!(judged.result, CaseResult::Failed, "{absent}");
            assert_eq!(judged.checks[0].got, None, "{absent}");
        }
    }

    #[test]
    fn given_a_body_that_is_not_json_when_judged_then_the_case_failed_and_says_so() {
        let judged = judged(&["code=1"], "<html>");
        assert_eq!(judged.result, CaseResult::Failed);
        assert_eq!(judged.note.as_deref(), Some(NOT_JSON_NOTE));
    }

    #[test]
    fn given_only_a_status_expected_when_the_body_is_not_json_then_the_case_passed() {
        let judged = judged(&["@status=200"], "<html>");
        assert_eq!(judged.result, CaseResult::Passed);
        assert_eq!(judged.note, None);
    }

    #[test]
    fn given_a_grpc_status_when_judged_then_its_case_does_not_matter() {
        let judged = spec(&["@status=not_found"]).judge(&Answer {
            status: Some(&Status::Name("NOT_FOUND".to_owned())),
            ..Answer::default()
        });
        assert_eq!(judged.result, CaseResult::Passed);
    }

    #[test]
    fn given_a_cut_body_when_judged_then_it_is_not_checked_unless_the_status_is_wrong() {
        let cut = |expect: &[&str]| {
            spec(expect).judge(&Answer {
                status: Some(&Status::Code(200)),
                body: Some(br#"{"code":1"#),
                cut: true,
                ..Answer::default()
            })
        };
        let unchecked = cut(&["code=1", "@status=200"]);
        assert_eq!(unchecked.result, CaseResult::Unchecked);
        assert_eq!(unchecked.note.as_deref(), Some(CUT_NOTE));
        assert_eq!(cut(&["code=1", "@status=500"]).result, CaseResult::Failed);
    }

    #[test]
    fn given_a_run_that_stopped_or_got_nothing_when_judged_then_the_case_failed() {
        let stopped = spec(&["code=1"]).judge(&Answer {
            status: Some(&Status::Code(200)),
            body: Some(br#"{"code":1}"#),
            stopped: true,
            ..Answer::default()
        });
        assert_eq!(stopped.result, CaseResult::Failed);
        assert_eq!(stopped.note.as_deref(), Some(STOPPED_NOTE));
        let nothing = spec(&["code=1"]).judge(&Answer::default());
        assert_eq!(nothing.result, CaseResult::Failed);
        assert_eq!(nothing.note.as_deref(), Some(NO_RESPONSE_NOTE));
    }

    #[test]
    fn given_a_long_value_in_the_response_when_judged_then_it_is_kept_cut() {
        let judged = judged(
            &["message=x"],
            &format!("{{\"message\":\"{}\"}}", "é".repeat(GOT_LIMIT + 1)),
        );
        let got = judged.checks[0].got.as_deref().unwrap();
        assert_eq!(got.chars().count(), GOT_LIMIT + 1);
        assert!(got.ends_with('…'));
    }
}
