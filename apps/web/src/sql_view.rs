//! A SQL request's result (record 131): the rows as a grid, what a write changed, and the
//! Commit and Roll back of a write the editor's Send left open.

use dioxus::prelude::*;
use protocol::EngineCall;

use crate::bridge;
use crate::controls::{Button, IconButton, Variant, hint};
use crate::dom;
use crate::grid::{GridIds, ResultGrid};
use crate::icons::{self, ICON_SIZE, glyph};
use crate::model::response::{SQL_COMMITTED, SQL_NOT_ROLLED_BACK, SQL_ROLLED_BACK};
use crate::model::sql::{Hold, OPEN_TRANSACTION, SqlGrid};
use crate::session::SessionStore;

const NO_ROWS: &str = "No rows match.";
const COPY_LABEL: &str = "Copy rows as TSV";
const COPIED_LABEL: &str = "Copied";
const COMMIT_LABEL: &str = "Commit";
const ROLL_BACK_LABEL: &str = "Roll back";
const COMMITTED_NOTE: &str = "Committed.";
const ROLLED_BACK_NOTE: &str = "Rolled back. Nothing changed.";
const NOT_ROLLED_BACK_NOTE: &str = "Not rolled back. What the statement changed may be kept.";
const ROLLED_BACK_ENDING: &str = "rolled-back";
const NOT_ROLLED_BACK_ENDING: &str = "not-rolled-back";
const COMMITTED_ENDING: &str = "committed";
const GRID: GridIds = GridIds {
    columns: "sql-columns",
    rows: "sql-rows",
    cell: "sql-cell",
};

/// What finishing a held transaction came to.
#[derive(Clone, PartialEq)]
enum Finishing {
    Waiting,
    Asking,
    Done(String),
    Failed(String),
}

/// `body` is the engine's SQL result; `history` is set when the run is a past one, which has no
/// transaction left to finish.
#[component]
pub fn SqlResultView(grid: SqlGrid, run_id: String, history: Option<i64>) -> Element {
    let mut copied = use_signal(|| false);
    let summary = grid.summary();
    let tsv = grid.as_tsv();
    let held = grid
        .hold
        .filter(|_| history.is_none() && grid.transaction == OPEN_TRANSACTION);
    rsx! {
        div { id: "sql-result", class: "flex min-h-0 flex-1 flex-col",
            if let Some(hold) = held {
                HoldBar { hold, run_id: run_id.clone() }
            }
            div { class: "flex h-tab shrink-0 items-center gap-2 border-b border-line px-gutter text-xs",
                span { id: "sql-summary", class: "text-ink tabular-nums", "{summary}" }
                if !grid.server.is_empty() {
                    span { class: "truncate text-ink-faint", "{grid.server}" }
                }
                span { class: "ml-auto", }
                if !grid.columns.is_empty() {
                    IconButton {
                        id: "sql-copy",
                        label: if copied() { COPIED_LABEL } else { COPY_LABEL },
                        onclick: move |_| {
                            let tsv = tsv.clone();
                            spawn(async move {
                                if dom::copy_text(&tsv).await {
                                    copied.set(true);
                                }
                            });
                        },
                        {glyph(if copied() { icons::CHECK } else { icons::COPY }, ICON_SIZE, "")}
                    }
                }
            }
            if let Some(note) = ending_note(&grid) {
                {hint(note)}
            }
            if !grid.columns.is_empty() {
                ResultGrid { columns: grid.columns.clone(), rows: grid.rows.clone(), ids: GRID, empty: NO_ROWS }
            }
        }
    }
}

/// The write the editor's Send left open, and the two ways to end it.
#[component]
fn HoldBar(hold: Hold, run_id: String) -> Element {
    let mut runs = use_context::<SessionStore>().runs;
    let mut finishing = use_signal(|| Finishing::Waiting);
    // The view is keyed by its body's handle, so the run it belongs to never changes under it.
    let run_id = use_signal(|| run_id);
    let mut finish = move |commit: bool| {
        finishing.set(Finishing::Asking);
        let run_id = run_id();
        spawn(async move {
            let answer = bridge::engine::<String>(EngineCall::SqlFinish {
                hold_id: hold.id,
                commit,
            })
            .await;
            let (note, status) = match answer {
                Ok(ending) if ending == COMMITTED_ENDING => (Finishing::Done(COMMITTED_NOTE.to_owned()), SQL_COMMITTED),
                Ok(ending) if ending == NOT_ROLLED_BACK_ENDING => {
                    (Finishing::Done(NOT_ROLLED_BACK_NOTE.to_owned()), SQL_NOT_ROLLED_BACK)
                }
                Ok(_) => (Finishing::Done(ROLLED_BACK_NOTE.to_owned()), SQL_ROLLED_BACK),
                Err(error) => {
                    finishing.set(Finishing::Failed(error.message));
                    return;
                }
            };
            runs.write().settle_status(&run_id, status);
            finishing.set(note);
        });
    };
    let waiting = format!("Not saved yet. Rolls back after {} s unless you commit.", hold.seconds);
    rsx! {
        div { id: "sql-hold", class: "flex shrink-0 items-center gap-2 border-b border-line px-gutter py-2 text-xs",
            match finishing() {
                Finishing::Waiting | Finishing::Asking => rsx! {
                    span { class: "min-w-0 flex-1 text-ink-dim", "{waiting}" }
                    Button {
                        id: "sql-roll-back",
                        variant: Variant::Neutral,
                        disabled: finishing() == Finishing::Asking,
                        onclick: move |_| finish(false),
                        "{ROLL_BACK_LABEL}"
                    }
                    Button {
                        id: "sql-commit",
                        variant: Variant::Primary,
                        disabled: finishing() == Finishing::Asking,
                        onclick: move |_| finish(true),
                        "{COMMIT_LABEL}"
                    }
                },
                Finishing::Done(note) => rsx! { span { id: "sql-finished", class: "text-ink", "{note}" } },
                Finishing::Failed(message) => rsx! { span { id: "sql-finish-failed", class: "text-danger", "{message}" } },
            }
        }
    }
}

/// How the transaction ended; the count is already in the toolbar above, and an open one has the
/// commit bar. Rows a write returned leave no room for it, unless something may be kept.
fn ending_note(grid: &SqlGrid) -> Option<&'static str> {
    match grid.transaction.as_str() {
        NOT_ROLLED_BACK_ENDING => Some(NOT_ROLLED_BACK_NOTE),
        _ if !grid.columns.is_empty() => None,
        ROLLED_BACK_ENDING => Some(ROLLED_BACK_NOTE),
        COMMITTED_ENDING => Some(COMMITTED_NOTE),
        _ => None,
    }
}
