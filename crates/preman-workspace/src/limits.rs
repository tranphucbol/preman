//! Numbers a request file bounds a run with. A value that is no such number is an error, so a limit
//! the file meant is never read as no limit; a run stops at it and lint lists it.

use preman_errors::PremanError;
use preman_yaml::Value;

/// The largest whole number a YAML number holds exactly.
const MAX_SAFE_WHOLE: f64 = 9_007_199_254_740_991.0;

pub const A_SPAN: &str = "a time in milliseconds";
const A_COUNT: &str = "a count of messages";
const A_SIZE: &str = "a size in MB";

/// One of them, by the dotted path a message names it with.
pub struct Limit {
    pub path: &'static str,
    min: i64,
    what: &'static str,
}

impl Limit {
    /// `None` when the request does not set it.
    pub fn read(&self, request: &Value) -> Result<Option<i64>, PremanError> {
        let (parents, name) = self.path.rsplit_once('.').unwrap_or(("", self.path));
        let parent = parents
            .split('.')
            .filter(|key| !key.is_empty())
            .try_fold(request, |value, key| value.get(key));
        whole_at_least(parent, name, self.path, self.min, self.what)
    }
}

pub static WEBSOCKET_MAX_MESSAGES: Limit = Limit {
    path: "preman.stopAfter.maxMessages",
    min: 1,
    what: A_COUNT,
};
pub static WEBSOCKET_IDLE: Limit = Limit {
    path: "preman.stopAfter.idleMs",
    min: 0,
    what: A_SPAN,
};
pub static WEBSOCKET_MAX_DURATION: Limit = Limit {
    path: "preman.stopAfter.maxDurationMs",
    min: 0,
    what: A_SPAN,
};
pub static WEBSOCKET_HANDSHAKE: Limit = Limit {
    path: "settings.handshakeTimeout",
    min: 0,
    what: A_SPAN,
};
pub static WEBSOCKET_MAX_PAYLOAD: Limit = Limit {
    path: "settings.maxPayload",
    min: 0,
    what: A_SIZE,
};
/// Every limit of a WebSocket request, in the order a run reads them.
pub static WEBSOCKET_LIMITS: [&Limit; 5] = [
    &WEBSOCKET_MAX_MESSAGES,
    &WEBSOCKET_IDLE,
    &WEBSOCKET_MAX_DURATION,
    &WEBSOCKET_MAX_PAYLOAD,
    &WEBSOCKET_HANDSHAKE,
];

/// `parent.name` as a whole number of at least `min`, `None` when it is absent or null.
pub fn whole_at_least(
    parent: Option<&Value>,
    name: &str,
    label: &str,
    min: i64,
    what: &str,
) -> Result<Option<i64>, PremanError> {
    let Some(value) = parent.and_then(|parent| parent.get(name)) else {
        return Ok(None);
    };
    if matches!(value, Value::Null) {
        return Ok(None);
    }
    whole_number(value)
        .filter(|number| *number >= min)
        .map(Some)
        .ok_or_else(|| {
            PremanError::new(format!(
                "{label} is {}, which is not {what}",
                value.json_stringify()
            ))
            .with_details([format!(
                "set {label} to a whole number, {min} or more, or leave it out"
            )])
        })
}

/// A number YAML holds exactly, as an integer.
pub fn whole_number(value: &Value) -> Option<i64> {
    let Value::Num(n) = *value else {
        return None;
    };
    (n.fract() == 0.0 && n.abs() <= MAX_SAFE_WHOLE).then_some(n as i64)
}
