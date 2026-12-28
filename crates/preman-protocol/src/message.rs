//! A WebSocket request's saved messages as its tab reads and writes them (record 152).

use serde::{Deserialize, Serialize};

use crate::NodeDocument;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedMessage {
    /// Its file from the workspace's root, which tells it from the others.
    pub file: String,
    pub name: String,
    /// `text`, `json`, `xml`, `html`, `hex` or `base64`.
    pub content_type: String,
    pub content: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedMessageList {
    /// In the order a run would send them, were all of them ticked.
    pub messages: Vec<SavedMessage>,
    /// One line for each file of the folder that does not read.
    #[serde(default)]
    pub problems: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case", rename_all_fields = "camelCase")]
pub enum MessageEdit {
    Create {
        name: String,
        content_type: String,
        content: String,
    },
    Save {
        file: String,
        content_type: String,
        content: String,
    },
    Rename {
        file: String,
        name: String,
    },
    Delete {
        file: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditedMessage {
    /// The message as it is now; none once it is deleted.
    #[serde(default)]
    pub message: Option<SavedMessage>,
    /// The request again: a first message, another name and a delete change it too.
    pub document: NodeDocument,
}
