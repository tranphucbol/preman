//! A Redis request's reply (record 138), drawn by what the server answered with.

use dioxus::prelude::*;
use futures_util::FutureExt;

use crate::controls::CopyButton;
use crate::editor::CodeEditor;
use crate::grid::{GridIds, ResultGrid};
use crate::kafka_view::FIGURE;
use crate::model::body::CodeLanguage;
use crate::model::redis::{NIL, RedisReply, Shown};
use crate::shell::AppearanceStore;

const COPY_LABEL: &str = "Copy reply";
const EMPTY_REPLY: &str = "The reply is empty.";
const GRID: GridIds = GridIds {
    columns: "redis-columns",
    rows: "redis-rows",
    cell: "redis-cell",
};

#[component]
pub fn RedisReplyView(reply: RedisReply) -> Element {
    let store = use_context::<AppearanceStore>();
    let variant = use_memo(move || (store.preferences)().theme().variant);
    let copy = reply.copy.clone();
    let read = Callback::new(move |()| {
        let copy = copy.clone();
        async move { Some(copy) }.boxed_local()
    });
    rsx! {
        div { id: "redis-reply", class: "flex min-h-0 flex-1 flex-col",
            div { class: "flex h-tab shrink-0 items-center gap-2 border-b border-line px-gutter text-xs",
                span { id: "redis-kind", class: "text-ink tabular-nums", "{reply.kind}" }
                span { class: "truncate text-ink-faint", "{reply.server}" }
                div { class: "ml-auto flex shrink-0 items-center",
                    CopyButton { label: COPY_LABEL, read }
                }
            }
            match reply.shown {
                Shown::Text { text, json } => rsx! {
                    CodeEditor {
                        doc: text,
                        variant,
                        language: if json { CodeLanguage::Json } else { CodeLanguage::Text },
                        read_only: true,
                        placeholder: EMPTY_REPLY,
                        on_event: move |_| {},
                    }
                },
                Shown::Figure(figure) => rsx! {
                    p { id: "redis-value", class: "px-gutter py-4 font-mono break-all select-text {FIGURE}", "{figure}" }
                },
                Shown::Word(word) => rsx! {
                    p { id: "redis-value", class: "p-gutter font-mono text-xs text-ink select-text", "{word}" }
                },
                Shown::Nil => rsx! {
                    p { id: "redis-value", class: "p-gutter font-mono text-xs text-ink-faint italic", "{NIL}" }
                },
                Shown::Grid { columns, rows } => rsx! {
                    ResultGrid { columns, rows, ids: GRID, empty: EMPTY_REPLY }
                },
            }
        }
    }
}
