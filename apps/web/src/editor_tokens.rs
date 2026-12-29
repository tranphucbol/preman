//! The `{{token}}`s of an editor whose text the engine interpolates: a clicked one opens its box,
//! and the list after `{{` offers the workspace's names. One hook, so an editor cannot have the
//! paint without the click.

use dioxus::prelude::*;

use crate::editor::EditorEvent;
use crate::model::suggest::VariableNames;
use crate::suggest::{Suggest, use_suggest};
use crate::token_box::{Anchor, ClickedToken, TokenBox};

/// Give the editor `token_clicks: true` and `variables`, hand it every event, and render
/// [`EditorTokens::token_box`] beside it.
#[derive(Clone, Copy)]
pub struct EditorTokens {
    pub variables: Memo<Option<VariableNames>>,
    clicked: Signal<Option<ClickedToken>>,
    focused: Signal<bool>,
    suggest: Suggest,
}

pub fn use_editor_tokens() -> EditorTokens {
    let clicked = use_signal(|| None::<ClickedToken>);
    let suggest = use_suggest();
    // Only an editor that took the focus is handed names: its island installs the list on the
    // first answer, and one nobody focused should carry none (record 121).
    let focused = use_signal(|| false);
    let variables = use_memo(move || if focused() { suggest.names() } else { None });
    EditorTokens {
        variables,
        clicked,
        focused,
        suggest,
    }
}

impl EditorTokens {
    pub fn on_event(mut self, event: &EditorEvent) {
        match event {
            EditorEvent::Focus => {
                if !*self.focused.peek() {
                    self.focused.set(true);
                }
                self.suggest.want();
            }
            EditorEvent::TokenClick { name, at } => self.clicked.set(Some(ClickedToken {
                name: name.clone(),
                at: Anchor {
                    left: at.left,
                    top: at.top,
                    width: at.width,
                    height: at.height,
                },
            })),
            _ => {}
        }
    }

    pub fn token_box(mut self, on_write: Option<EventHandler<String>>) -> Element {
        rsx! {
            for token in (self.clicked)().into_iter() {
                TokenBox {
                    key: "{token.name}",
                    clicked: token.clone(),
                    on_dismiss: move |()| self.clicked.set(None),
                    on_write,
                }
            }
        }
    }
}
