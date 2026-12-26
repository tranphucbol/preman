//! What Settings → MCP reads about the skill for coding agents (record 147): each copy of it in the
//! home folder, the agents that read that copy, and what can be done with it.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillView {
    pub copies: Vec<SkillCopy>,
}

/// One skill folder. Three of the agents share one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillCopy {
    pub agents: Vec<SkillAgent>,
    /// The folder, with `~` for the home folder.
    pub folder: String,
    pub state: SkillState,
    /// Why the update at the app's start failed, one line each. It can stand beside any state: what
    /// a killed preman left next to the folder stops the update whatever the folder holds.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillAgent {
    /// The id `preman skill --agent` takes.
    pub id: String,
    /// The agent is on this computer.
    pub found: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SkillState {
    Missing,
    Installed,
    /// Untouched and older than the app. The app updates such a copy when it starts, so it is seen
    /// only when that failed, or when something put an older copy there since.
    Outdated,
    /// Not what preman wrote, so it is the person's. `update`: the app has a later skill than the
    /// one the copy started from.
    Changed {
        update: bool,
    },
    /// The folder is a symbolic link, which preman does not write through.
    Linked {
        to: String,
    },
    /// The skill cannot go there.
    Blocked {
        reason: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn given_every_state_when_serialized_then_it_is_tagged_and_reads_back_the_same() {
        let states = [
            (SkillState::Missing, r#"{"kind":"missing"}"#),
            (SkillState::Installed, r#"{"kind":"installed"}"#),
            (SkillState::Outdated, r#"{"kind":"outdated"}"#),
            (
                SkillState::Changed { update: true },
                r#"{"kind":"changed","update":true}"#,
            ),
            (
                SkillState::Linked {
                    to: "~/skills".to_owned(),
                },
                r#"{"kind":"linked","to":"~/skills"}"#,
            ),
            (
                SkillState::Blocked {
                    reason: "a file".to_owned(),
                },
                r#"{"kind":"blocked","reason":"a file"}"#,
            ),
        ];
        for (state, text) in states {
            assert_eq!(serde_json::to_string(&state).ok().as_deref(), Some(text));
            assert_eq!(serde_json::from_str::<SkillState>(text).ok(), Some(state));
        }
    }
}
