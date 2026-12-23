//! Reads every answer and event of the shell through one deserializer.
//!
//! Serde compiles a type's reader once for each deserializer it is read with. Types with an
//! internal tag or a flattened field always go through serde's own buffer, so reading the others
//! straight from the text would ship a second copy of most of the protocol. A flattened field
//! brings them all onto the buffer.

use protocol::EngineError;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};

#[derive(Deserialize)]
#[serde(bound = "T: DeserializeOwned")]
struct Envelope<T> {
    #[serde(flatten)]
    reply: Reply<T>,
}

/// What both of the engine's answers have (`EngineResponse`).
#[derive(Deserialize)]
#[serde(bound = "T: DeserializeOwned")]
struct Reply<T> {
    #[serde(default, deserialize_with = "present")]
    data: Option<T>,
    #[serde(default)]
    error: Option<EngineError>,
}

/// A `null` is an answer: `T` reads it, instead of the field reading as absent.
fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(from: D) -> Result<Option<T>, D::Error> {
    T::deserialize(from).map(Some)
}

/// The `data` of an engine's answer as `T`, or the error it holds instead.
pub fn answer<T: DeserializeOwned>(text: &str) -> Result<T, EngineError> {
    match serde_json::from_str::<Envelope<T>>(text) {
        Ok(Envelope {
            reply: Reply { data: Some(data), .. },
        }) => Ok(data),
        Ok(Envelope { reply }) => Err(reply.error.unwrap_or_else(|| unreadable("it holds no data"))),
        Err(error) => Err(unreadable(&error.to_string())),
    }
}

fn unreadable(reason: &str) -> EngineError {
    EngineError {
        message: format!("unreadable answer: {reason}"),
        details: Vec::new(),
        exit_code: 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use protocol::{EnginePush, EngineResponse};

    fn text(response: &EngineResponse) -> String {
        serde_json::to_string(response).unwrap()
    }

    #[test]
    fn given_an_engine_answer_when_read_then_integers_nulls_and_errors_survive() {
        let big = u64::MAX;
        assert_eq!(answer::<u64>(&text(&EngineResponse::ok(1, &big))), Ok(big));
        assert_eq!(
            answer::<Option<String>>(&text(&EngineResponse::ok(1, &None::<String>))),
            Ok(None)
        );
        assert_eq!(answer::<()>(&text(&EngineResponse::ok(1, &()))), Ok(()));
        let refused = EngineError {
            message: "no".to_owned(),
            details: vec!["why".to_owned()],
            exit_code: 2,
        };
        assert_eq!(
            answer::<()>(&text(&EngineResponse::err(1, refused.clone()))),
            Err(refused)
        );
    }

    #[test]
    fn given_an_object_when_read_then_its_keys_keep_their_order() {
        let read = answer::<serde_json::Value>(r#"{"ok":true,"data":{"b":1,"a":{"z":null,"c":[1.0,2]}}}"#).unwrap();
        assert_eq!(read.to_string(), r#"{"b":1,"a":{"z":null,"c":[1.0,2]}}"#);
    }

    #[test]
    fn given_an_answer_of_another_shape_when_read_then_it_is_unreadable() {
        assert!(
            answer::<u64>(r#"{"ok":true,"data":"x"}"#)
                .unwrap_err()
                .message
                .starts_with("unreadable answer: ")
        );
        assert!(answer::<EnginePush>(r#"{"ok":true}"#).is_err());
    }
}
