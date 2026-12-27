//! The skill this build carries.

use std::collections::BTreeMap;

use sha2::{Digest, Sha256};

/// The folder's name on disk, which is also the name an agent lists.
pub const SKILL_NAME: &str = "preman";

macro_rules! embedded {
    ($($path:literal),* $(,)?) => {
        &[$(($path, include_str!(concat!("../../../skills/preman/", $path)))),*]
    };
}

/// Every file of `skills/preman`; a test holds this list to the folder.
const EMBEDDED: &[(&str, &str)] = embedded![
    "SKILL.md",
    "references/connections.md",
    "references/flows.md",
    "references/grpc.md",
    "references/http.md",
    "references/kafka.md",
    "references/mcp.md",
    "references/mock.md",
    "references/redis.md",
    "references/running.md",
    "references/scripts.md",
    "references/sql.md",
    "references/variables-and-secrets.md",
    "references/websocket.md",
    "references/workflow.md",
];

/// A skill to install: its files by their path in the folder, with `/` on every system.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skill {
    pub version: String,
    files: BTreeMap<String, String>,
}

impl Skill {
    /// The skill embedded in this build. `version` is the front end's own, because the workspace's
    /// crates carry no release version.
    pub fn embedded(version: &str) -> Self {
        Self::new(version, EMBEDDED.iter().copied())
    }

    pub fn new<'a>(version: &str, files: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
        Self {
            version: version.to_owned(),
            files: files
                .into_iter()
                .map(|(path, text)| (path.to_owned(), text.replace("\r\n", "\n")))
                .collect(),
        }
    }

    pub fn files(&self) -> &BTreeMap<String, String> {
        &self.files
    }

    pub(crate) fn hashes(&self) -> BTreeMap<String, String> {
        self.files
            .iter()
            .map(|(path, text)| (path.clone(), hash(text.as_bytes())))
            .collect()
    }
}

/// A file's hash with Windows line endings read as `\n`, so a checkout that converts them does not
/// look like an edit.
pub(crate) fn hash(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    let mut rest = bytes;
    while let Some(at) = rest.windows(2).position(|pair| pair == b"\r\n") {
        hasher.update(&rest[..at]);
        rest = &rest[at + 1..];
    }
    hasher.update(rest);
    format!("{:x}", hasher.finalize())
}
