//! The skill for coding agents in Settings → MCP (record 147): the last row of each agent's tab.

use std::rc::Rc;

use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use protocol::EngineError;
use protocol::skill::SkillView;

use crate::bridge::{self, SkillChange};
use crate::controls::{Button, Variant as ButtonVariant, path_breaks};
use crate::icons::{self, MARK_SIZE, glyph};
use crate::model::mcp::Client;
use crate::model::skill::{INSTALLED, Lead, Question, agent_id, skill_row, waiting};
use crate::session::{Ask, SessionStore};
use crate::settings::ViewFailure;

/// Held by Settings rather than by the MCP view: the side list says that an update waits for a word.
#[derive(Clone, Copy)]
pub struct SkillStore(Signal<Option<Result<SkillView, EngineError>>>);

impl SkillStore {
    pub fn new() -> Self {
        Self(Signal::new(None))
    }

    /// The agent whose copy has an update that waits for the reader, if one does.
    pub fn waiting(self) -> Option<Client> {
        match &*self.0.read() {
            Some(Ok(view)) => waiting(view),
            _ => None,
        }
    }

    /// Settings may have closed while the shell worked, so what it answers is kept only if the
    /// store is still there.
    fn keep(self, answer: Result<SkillView, EngineError>) {
        let mut shown = self.0;
        if let Ok(mut shown) = shown.try_write() {
            *shown = Some(answer);
        }
    }

    pub async fn load(self) {
        self.keep(bridge::skill_view().await);
    }

    async fn change(self, change: SkillChange, client: Client, force: bool, failed: ViewFailure) {
        match bridge::change_skill(change, agent_id(client), force).await {
            Ok(view) => self.keep(Ok(view)),
            Err(error) => {
                failed.fail(error);
                // What refused it may be new, and then the next try has a question to ask.
                self.load().await;
            }
        }
    }
}

/// `on_act` runs before a change, so the pane can hold on to the tab it was made in.
#[component]
pub fn SkillRow(client: Client, on_act: EventHandler<()>) -> Element {
    let session = use_context::<SessionStore>();
    let failed = use_context::<ViewFailure>();
    let skills = use_context::<SkillStore>();
    let row = match &*skills.0.read() {
        None => return rsx! {},
        Some(Err(error)) => {
            return rsx! {
                p { id: "mcp-skill-error", class: "border-t border-line pt-4 text-2xs wrap-anywhere text-ink-faint", {path_breaks(&error.message)} }
            };
        }
        Some(Ok(view)) => skill_row(view, client),
    };
    let Some(row) = row else {
        return rsx! {};
    };
    // Forever, not `spawn`: from a question this runs in the dialog's scope, which unmounts as it
    // calls us, and a change goes on when Settings closes.
    let act = move |change: SkillChange, question: Option<Question>| {
        on_act.call(());
        let Some(question) = question else {
            spawn_forever(skills.change(change, client, false, failed));
            return;
        };
        session.ask(Ask::Confirm {
            title: question.title.to_owned(),
            body: question.body,
            submit: question.submit.to_owned(),
            on_confirm: Rc::new(move || {
                spawn_forever(skills.change(change, client, true, failed));
            }),
        });
    };
    let agents = row.agents;
    let ask_update = row.ask_update;
    let ask_remove = row.ask_remove;
    rsx! {
        div { class: "border-t border-line pt-4",
            div { id: "mcp-skill", class: "flex items-center gap-3",
                match row.lead {
                    Lead::Install => rsx! {
                        Button {
                            id: "mcp-skill-install",
                            variant: ButtonVariant::Neutral,
                            aria_label: "Install the skill for {agents}",
                            onclick: move |_| act(SkillChange::Install, None),
                            "Install skill"
                        }
                    },
                    Lead::Update => rsx! {
                        Button {
                            id: "mcp-skill-update",
                            variant: ButtonVariant::Neutral,
                            aria_label: "Update the skill for {agents}",
                            onclick: {
                                let question = ask_update.clone();
                                move |_| act(SkillChange::Install, question.clone())
                            },
                            if ask_update.is_some() { "Update skill…" } else { "Update skill" }
                        }
                    },
                    Lead::Installed => rsx! {
                        span { id: "mcp-skill-installed", class: "inline-flex h-control-lg shrink-0 items-center gap-1.5 text-xs text-ink",
                            {glyph(icons::CHECK, MARK_SIZE, "shrink-0 text-ok")}
                            {INSTALLED}
                        }
                    },
                }
                span { id: "mcp-skill-text", class: "min-w-0 flex-1 text-2xs wrap-anywhere text-ink-faint", {path_breaks(&row.text)} }
                if row.removable {
                    Button {
                        id: "mcp-skill-remove",
                        variant: ButtonVariant::Quiet,
                        tier: crate::controls::Tier::Content,
                        aria_label: "Remove the skill for {agents}",
                        onclick: {
                            let question = ask_remove.clone();
                            move |_| act(SkillChange::Remove, question.clone())
                        },
                        if ask_remove.is_some() { "Remove…" } else { "Remove" }
                    }
                }
            }
        }
    }
}
