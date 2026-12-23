//! Rows and columns of typed cells, for a SQL result (record 131) and for a Redis reply that is a
//! list (record 138): the picked cell's whole value reads below the rows.

use std::collections::HashSet;

use dioxus::prelude::*;

use crate::controls::hint;
use crate::model::sql::{Cell, CellKind, GridColumn};
use crate::virtual_rows::VirtualRows;

const COLUMN_HEAD: &str = "text-2xs text-ink-faint";
/// Widths in `ch` of the mono face, so a column is as wide as what it holds, within bounds.
const MIN_COLUMN_CH: usize = 4;
const MAX_COLUMN_CH: usize = 40;
const COLUMN_PADDING_CH: usize = 3;
/// The row-number column: wide enough for 99,999.
const INDEX_CH: usize = 6;

/// The ids of a grid's three parts, whole literals so a search for one finds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GridIds {
    pub columns: &'static str,
    pub rows: &'static str,
    pub cell: &'static str,
}

/// `empty` is what a grid without a row says.
#[component]
pub fn ResultGrid(columns: Vec<GridColumn>, rows: Vec<Vec<Cell>>, ids: GridIds, empty: &'static str) -> Element {
    let mut selected = use_signal(|| None::<(usize, usize)>);
    let expanded = use_signal(HashSet::<String>::new);
    let widths: Vec<usize> = columns
        .iter()
        .enumerate()
        .map(|(at, column)| width_of(column, &rows, at))
        .collect();
    let total_ch: usize = INDEX_CH + widths.iter().sum::<usize>();
    let keys: Vec<String> = (0..rows.len()).map(|index| index.to_string()).collect();
    let picked = selected().and_then(|(row, column)| rows.get(row).and_then(|cells| cells.get(column)).cloned());
    let paint = {
        let widths = widths.clone();
        Callback::new(move |index: usize| {
            let cells = rows.get(index).cloned().unwrap_or_default();
            let on = selected();
            rsx! {
                div { class: "flex h-row items-center border-b border-line font-mono text-xs", "data-row": "{index}",
                    span { class: "shrink-0 pr-3 text-right text-ink-faint tabular-nums", style: "width: {INDEX_CH}ch", "{index + 1}" }
                    for (column, cell) in cells.into_iter().enumerate() {
                        {
                            let here = on == Some((index, column));
                            let width = widths.get(column).copied().unwrap_or(MIN_COLUMN_CH);
                            rsx! {
                                button {
                                    key: "{column}",
                                    r#type: "button",
                                    class: cell_class(&cell, here),
                                    style: "width: {width}ch",
                                    title: "{cell.full}",
                                    "data-cell": "{index}:{column}",
                                    onclick: move |_| selected.set(Some((index, column))),
                                    "{cell.shown}"
                                }
                            }
                        }
                    }
                }
            }
        })
    };
    rsx! {
        div { class: "flex min-h-0 flex-1 flex-col overflow-x-auto",
            div { class: "flex min-h-0 flex-1 flex-col", style: "min-width: {total_ch}ch",
                div { id: ids.columns, class: "flex h-row shrink-0 items-center border-b border-line font-mono text-xs",
                    span { class: "shrink-0", style: "width: {INDEX_CH}ch" }
                    for (at, column) in columns.iter().enumerate() {
                        span {
                            key: "{at}",
                            class: if column.numeric { "shrink-0 truncate px-2 text-right {COLUMN_HEAD}" } else { "shrink-0 truncate px-2 {COLUMN_HEAD}" },
                            style: "width: {widths[at]}ch",
                            title: "{column.type_name}",
                            "{column.name}"
                        }
                    }
                }
                if keys.is_empty() {
                    {hint(empty)}
                } else {
                    VirtualRows { id: ids.rows, keys, expanded, row: paint }
                }
            }
        }
        if let Some(cell) = picked {
            div { id: ids.cell, class: "max-h-24 shrink-0 overflow-auto border-t border-line px-gutter py-1.5 font-mono text-xs break-all text-ink select-text",
                if cell.kind == CellKind::Null {
                    span { class: "text-ink-faint italic", "{cell.full}" }
                } else {
                    "{cell.full}"
                }
            }
        }
    }
}

fn cell_class(cell: &Cell, selected: bool) -> String {
    let align = if cell.kind == CellKind::Number {
        "text-right tabular-nums"
    } else {
        "text-left"
    };
    let ink = match cell.kind {
        CellKind::Null => "text-ink-faint italic",
        CellKind::Json => "text-ink-dim",
        CellKind::Number | CellKind::Text => "text-ink",
    };
    let ring = if selected { "bg-selected" } else { "hover:bg-hover" };
    format!("h-full shrink-0 truncate px-2 {align} {ink} {ring} focus:outline-none")
}

fn width_of(column: &GridColumn, rows: &[Vec<Cell>], at: usize) -> usize {
    let widest = rows
        .iter()
        .filter_map(|row| row.get(at))
        .map(|cell| cell.shown.chars().count())
        .chain(std::iter::once(column.name.chars().count()))
        .max()
        .unwrap_or(MIN_COLUMN_CH);
    widest.clamp(MIN_COLUMN_CH, MAX_COLUMN_CH) + COLUMN_PADDING_CH
}
