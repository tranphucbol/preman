//! A WebSocket's conversation (record 152): one list, newest first, of what was sent and received,
//! from the row that says it connected to the one that says how it ended.

use std::collections::HashSet;
use std::rc::Rc;

use dioxus::prelude::*;
use futures_util::FutureExt;
use protocol::{DialogAsk, SentRequest, SseFrame};

use crate::bridge;
use crate::controls::{CopyButton, CopyRead, IconButton, Segment, Segmented, Tier};
use crate::dom;
use crate::icons::{self, CARET_SIZE, ICON_SIZE, glyph};
use crate::model::body::format_bytes;
use crate::model::runs::RequestRun;
use crate::model::stream::{frame_time, message_count_label};
use crate::model::websocket::{
    DROPPED, DUMP_BYTES, close_text, decode_base64, dump, dump_note, hex, subprotocol, tells_failure,
};
use crate::response_pane::records_compact;
use crate::stream_viewer::{ARROW_SIZE, DIRECTION_COLUMN, FrameRow, TIME_COLUMN, editor_box_height};
use crate::virtual_rows::VirtualRows;

const CONNECTED_KEY: &str = "connected";
const CLOSED_KEY: &str = "closed";
/// Bytes on a line of the dump: 16, or 8 where the pane has no room for them.
const DUMP_LINE: usize = 16;
const DUMP_LINE_NARROW: usize = 8;
const DUMP_MAX_LINES: usize = 18;
const HEX_VIEW: &str = "hex";
const BASE64_VIEW: &str = "base64";
const BINARY_NAME: &str = "message.bin";

#[derive(Debug, Clone, PartialEq)]
enum Row {
    Connected,
    Frame(Rc<SseFrame>),
    Closed,
}

#[component]
pub fn ConversationView(run: RequestRun) -> Element {
    let mut expanded = use_signal(HashSet::<String>::new);
    let Some(stream) = run.stream.clone() else {
        return rsx! {};
    };
    let mut rows = Vec::with_capacity(stream.frames.len() + 2);
    if stream.close.is_some() {
        rows.push(Row::Closed);
    }
    rows.extend(stream.frames.iter().rev().cloned().map(Row::Frame));
    rows.push(Row::Connected);
    let keys: Vec<String> = rows
        .iter()
        .map(|row| match row {
            Row::Connected => CONNECTED_KEY.to_owned(),
            Row::Closed => CLOSED_KEY.to_owned(),
            Row::Frame(frame) => frame.seq.to_string(),
        })
        .collect();
    let url = match &run.sent {
        Some(SentRequest::WebSocket { url, .. }) => url.clone(),
        _ => String::new(),
    };
    let offset = dom::utc_offset_minutes();
    let (state_class, state) = if stream.open {
        ("text-ok", "Connected")
    } else {
        ("text-ink-faint", "Closed")
    };
    let count = message_count_label(stream.frames.len() as u64, stream.total, stream.unbroken());
    let failure = run
        .failure
        .as_ref()
        .filter(|_| stream.close.as_ref().is_some_and(|(close, _)| tells_failure(close)))
        .map(|failure| failure.message.clone());
    let (opened_at, close) = (stream.opened_at, stream.close.clone());
    let paint = use_callback(move |index: usize| match rows.get(index).cloned() {
        None => rsx! {},
        Some(Row::Connected) => event_row(CONNECTED_KEY, icons::PLUG, false, &url, opened_at, offset),
        Some(Row::Closed) => {
            let Some((close, at)) = &close else {
                return rsx! {};
            };
            let dropped = close.code == DROPPED;
            let (word, mark) = if dropped {
                ("dropped", icons::CLOSE)
            } else {
                (CLOSED_KEY, icons::PLUG)
            };
            event_row(word, mark, dropped, &close_text(close), Some(*at), offset)
        }
        Some(Row::Frame(frame)) => {
            let key = frame.seq.to_string();
            rsx! {
                FrameRow {
                    open: expanded.read().contains(&key),
                    frame,
                    offset,
                    talk: true,
                    on_toggle: move |seq: u64| {
                        let key = seq.to_string();
                        let mut open = expanded.write();
                        if !open.remove(&key) {
                            open.insert(key);
                        }
                    },
                }
            }
        }
    });
    rsx! {
        div { id: "stream-viewer", class: "flex min-h-0 flex-1 flex-col",
            div { class: "flex h-tab shrink-0 items-center gap-2 border-b border-line px-2",
                if let Some(protocol) = subprotocol(run.head.as_ref()) {
                    span { id: "ws-protocol", class: "min-w-0 truncate font-mono text-2xs text-ink-dim", title: "Subprotocol", "{protocol}" }
                }
                span { id: "stream-count", class: "shrink-0 text-2xs text-ink-faint tabular-nums", "{count}" }
                span { class: "shrink-0 text-2xs text-ink-faint tabular-nums", "{format_bytes(stream.byte_length)}" }
                div { class: "flex-1" }
                span { id: "stream-state", role: "status", class: "shrink-0 text-2xs {state_class}", "{state}" }
            }
            if let Some(failure) = failure {
                p { id: "ws-failure", class: "shrink-0 border-b border-line px-2 py-1.5 text-2xs text-warn", "{failure}" }
            }
            VirtualRows { keys, expanded, row: paint }
        }
    }
}

/// `connected`, `closed` or `dropped`: a row with nothing to open.
fn event_row(word: &str, mark: &'static str, danger: bool, text: &str, at: Option<f64>, offset: i32) -> Element {
    let (mark_class, text_class) = if danger {
        ("shrink-0 text-danger", "text-ink")
    } else {
        ("shrink-0 text-ink-faint", "text-ink-dim")
    };
    let word_class = if danger { "text-danger" } else { "text-ink-faint" };
    rsx! {
        div { class: "border-b border-line/50", "data-event": "{word}",
            div { class: "flex h-row w-full items-center gap-2 px-2",
                {glyph(mark, ARROW_SIZE, mark_class)}
                span { class: "shrink-0 font-mono text-2xs {DIRECTION_COLUMN} {word_class}", "{word}" }
                span { class: "min-w-0 flex-1 truncate font-mono text-2xs select-text {text_class}", "{text}" }
                span { class: "shrink-0 text-right font-mono text-2xs text-ink-faint {TIME_COLUMN}",
                    if let Some(at) = at { "{frame_time(at, offset)}" }
                }
                // Where the other rows have their caret, so the clocks stand in one column.
                span { class: "shrink-0", style: "width: {CARET_SIZE}px" }
            }
        }
    }
}

/// An opened binary message: its bytes beside the text in them, or as Base64.
#[component]
pub fn BinaryDetail(frame: Rc<SseFrame>) -> Element {
    let mut view = use_signal(|| HEX_VIEW.to_owned());
    let mut failure = use_signal(|| None::<String>);
    let seq = frame.seq;
    let bytes = use_memo(use_reactive!(|frame| decode_base64(&frame.data)));
    let as_hex = view.read().as_str() == HEX_VIEW;
    let read: CopyRead = {
        let frame = Rc::clone(&frame);
        Callback::new(move |()| {
            let text = if view.peek().as_str() == HEX_VIEW {
                hex(&bytes.peek())
            } else {
                frame.data.clone()
            };
            async move { Some(text) }.boxed_local()
        })
    };
    let a_line = if records_compact() { DUMP_LINE_NARROW } else { DUMP_LINE };
    let held = bytes.read();
    let shown = &held[..held.len().min(DUMP_BYTES)];
    let note = dump_note(held.len());
    let base64 = frame.data.get(..DUMP_BYTES).unwrap_or(&frame.data).to_owned();
    let save = Rc::clone(&frame);
    rsx! {
        div { class: "flex flex-col gap-1 pt-0.5 pr-2 pb-2 pl-7",
            div { class: "flex items-center gap-1",
                Segmented {
                    name: format!("ws-bytes-{seq}"),
                    label: "Show the bytes as",
                    tier: Tier::Chrome,
                    segments: vec![
                        Segment { id: format!("ws-hex-{seq}"), value: HEX_VIEW.to_owned(), label: "Hex".to_owned() },
                        Segment { id: format!("ws-base64-{seq}"), value: BASE64_VIEW.to_owned(), label: "Base64".to_owned() },
                    ],
                    selected: view(),
                    on_pick: move |picked| view.set(picked),
                }
                div { class: "flex-1" }
                CopyButton { label: "Copy message", read }
                IconButton {
                    id: "ws-save-{seq}",
                    label: "Save to a file",
                    onclick: move |_| {
                        let ask = DialogAsk::SaveBytes { suggested_name: BINARY_NAME.to_owned(), base64: save.data.clone() };
                        async move { failure.set(bridge::dialog(&ask).await.err().map(|error| error.message)) }
                    },
                    {glyph(icons::EXPORT, ICON_SIZE, "")}
                }
            }
            if let Some(failure) = failure() {
                p { class: "text-2xs text-danger", "{failure}" }
            }
            div {
                class: "overflow-auto rounded-sm border border-line bg-canvas px-2 py-1.5 font-mono select-text",
                style: "max-height: {editor_box_height(DUMP_MAX_LINES)}; font-size: var(--editor-font-size); line-height: 1.55",
                if as_hex {
                    for line in dump(shown, a_line) {
                        div { key: "{line.offset}", class: "flex w-max gap-4 whitespace-pre",
                            span { class: "text-ink-faint", "{line.offset}" }
                            span { class: "text-ink", style: "width: {a_line * 3 - 1}ch", "{line.hex}" }
                            span { class: "text-ink-dim", "{line.text}" }
                        }
                    }
                } else {
                    p { class: "break-all text-ink", "{base64}" }
                }
            }
            if let Some(note) = note {
                p { class: "text-2xs text-ink-faint", "{note}" }
            }
        }
    }
}
