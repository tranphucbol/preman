//! A WebSocket request's saved messages in its tab, and what was typed into them and not saved
//! (record 152). Each message is a file of its own, so its unsaved text is not one of the tab's
//! field edits: Connect saves the request, and only Save writes these.

use protocol::{SavedMessage, SavedMessageList};
use serde::{Deserialize, Serialize};

/// The formats a message is written in, as the file names them and as the page does.
pub const FORMATS: [(&str, &str); 6] = [
    (JSON, "JSON"),
    ("text", "Text"),
    ("xml", "XML"),
    ("html", "HTML"),
    (HEX, "Hex"),
    (BASE64, "Base64"),
];
pub const JSON: &str = "json";
const HEX: &str = "hex";
const BASE64: &str = "base64";
pub const NEW_MESSAGE: &str = "New message";
const MESSAGE_FILES: [&str; 2] = [".message.yaml", ".message.yml"];
const VARIABLE_OPEN: &str = "{{";
const HEX_DIGITS_A_BYTE: usize = 2;
const BASE64_PAD: char = '=';
const BASE64_BITS: usize = 6;
const BYTE_BITS: usize = 8;

pub fn format_label(format: &str) -> &str {
    FORMATS
        .iter()
        .find(|(id, _)| *id == format)
        .map_or(format, |(_, label)| label)
}

pub fn is_message_file(node_id: &str) -> bool {
    MESSAGE_FILES.iter().any(|suffix| node_id.ends_with(suffix))
}

/// How many bytes a Hex or Base64 text stands for; `None` for a text format, for text that is
/// neither, and while a variable has still to be filled in.
pub fn byte_count(format: &str, content: &str) -> Option<usize> {
    if content.contains(VARIABLE_OPEN) {
        return None;
    }
    let digits: Vec<char> = content.chars().filter(|c| !c.is_whitespace()).collect();
    match format {
        HEX => (digits.iter().all(char::is_ascii_hexdigit) && digits.len().is_multiple_of(HEX_DIGITS_A_BYTE))
            .then_some(digits.len() / HEX_DIGITS_A_BYTE),
        BASE64 => {
            let kept = digits.iter().rposition(|c| *c != BASE64_PAD).map_or(0, |at| at + 1);
            digits[..kept]
                .iter()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/'))
                .then(|| kept * BASE64_BITS / BYTE_BITS)
        }
        _ => None,
    }
}

/// A message as the tab holds it: what a file has, or what was typed over it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageDraft {
    /// `None` for a message no file holds yet.
    #[serde(default)]
    pub file: Option<String>,
    pub name: String,
    pub content_type: String,
    #[serde(default)]
    pub content: String,
    /// Its file changed on disk since: the editor asks which to keep.
    #[serde(skip)]
    pub conflicted: bool,
}

impl MessageDraft {
    fn new_message() -> Self {
        Self {
            file: None,
            name: String::new(),
            content_type: JSON.to_owned(),
            content: String::new(),
            conflicted: false,
        }
    }

    /// Whether losing it would lose work: a new message somebody opened and left empty is none.
    fn is_work(&self) -> bool {
        self.file.is_some() || !self.content.is_empty() || !self.name.is_empty()
    }
}

impl From<&SavedMessage> for MessageDraft {
    fn from(saved: &SavedMessage) -> Self {
        Self {
            file: Some(saved.file.clone()),
            name: saved.name.clone(),
            content_type: saved.content_type.clone(),
            content: saved.content.clone(),
            conflicted: false,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Picked<T = ()> {
    /// Nobody picked: the first saved message, or a new one when there is none.
    #[default]
    First,
    New,
    File(T),
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Composer {
    saved: Vec<SavedMessage>,
    /// A line for each message file that does not read.
    pub problems: Vec<String>,
    picked: Picked<String>,
    drafts: Vec<MessageDraft>,
    /// How often the folder was asked for, and a message written, in this tab: see [`Reading`].
    reads: u32,
    writes: u32,
}

/// One read of the folder, to tell an answer that comes late.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reading {
    reads: u32,
    writes: u32,
}

fn file_name(file: &str) -> &str {
    file.rsplit('/').next().unwrap_or(file)
}

impl Composer {
    pub fn saved(&self) -> &[SavedMessage] {
        &self.saved
    }

    pub fn drafts(&self) -> &[MessageDraft] {
        &self.drafts
    }

    pub fn dirty(&self) -> bool {
        self.drafts.iter().any(MessageDraft::is_work)
    }

    fn has(&self, file: &str) -> bool {
        self.saved.iter().any(|message| message.file == file)
    }

    fn draft(&self, file: Option<&str>) -> Option<&MessageDraft> {
        self.drafts.iter().find(|draft| draft.file.as_deref() == file)
    }

    /// The unsaved messages whose file is gone. Nothing but this tab has their text.
    fn gone(&self) -> impl Iterator<Item = &MessageDraft> {
        self.drafts
            .iter()
            .filter(|draft| draft.file.as_ref().is_some_and(|file| !self.has(file)))
    }

    /// The file, name and format of each message the list shows: every saved one with its format as
    /// the editor has it, then each whose file is gone.
    pub fn listed(&self) -> Vec<(&str, &str, &str)> {
        let saved = self.saved.iter().map(|message| {
            let format = self
                .draft(Some(&message.file))
                .map_or(&message.content_type, |draft| &draft.content_type);
            (message.file.as_str(), message.name.as_str(), format.as_str())
        });
        let gone = self
            .gone()
            .filter_map(|draft| Some((draft.file.as_deref()?, draft.name.as_str(), draft.content_type.as_str())));
        saved.chain(gone).collect()
    }

    /// The file of the message the editor shows; `None` for the new one.
    fn shown_file(&self) -> Option<&str> {
        match &self.picked {
            Picked::File(file) if self.has(file) || self.draft(Some(file)).is_some() => Some(file),
            Picked::New => None,
            // One whose file went while nobody had picked it stays in sight.
            _ => self
                .gone()
                .next()
                .and_then(|draft| draft.file.as_deref())
                .or_else(|| self.saved.first().map(|message| message.file.as_str())),
        }
    }

    /// The message the editor shows, with what was typed into it.
    pub fn shown(&self) -> MessageDraft {
        let file = self.shown_file();
        self.draft(file)
            .cloned()
            .or_else(|| {
                self.saved
                    .iter()
                    .find(|message| Some(message.file.as_str()) == file)
                    .map(MessageDraft::from)
            })
            .unwrap_or_else(MessageDraft::new_message)
    }

    /// What the new message is called when it is saved.
    pub fn new_name(&self) -> String {
        self.draft(None)
            .map(|draft| draft.name.clone())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| self.free_name(NEW_MESSAGE))
    }

    /// `name`, or `name 2` and so on while a saved message has it.
    pub fn free_name(&self, name: &str) -> String {
        let taken = |name: &str| self.saved.iter().any(|message| message.name == name);
        if !taken(name) {
            return name.to_owned();
        }
        (2_u32..)
            .map(|number| format!("{name} {number}"))
            .find(|name| !taken(name))
            .unwrap_or_default()
    }

    pub fn pick(&mut self, file: &str) {
        self.picked = Picked::File(file.to_owned());
    }

    pub fn pick_new(&mut self) {
        self.picked = Picked::New;
    }

    /// What was typed into `file`'s message, whichever is shown now: an editor hands over its last
    /// text as it goes away.
    pub fn write(&mut self, file: Option<&str>, change: impl FnOnce(&mut MessageDraft)) {
        let mut draft = match self.draft(file) {
            Some(draft) => draft.clone(),
            None => match self.saved.iter().find(|message| Some(message.file.as_str()) == file) {
                Some(saved) => saved.into(),
                None if file.is_none() => MessageDraft::new_message(),
                // Deleted while its editor was on its way out.
                None => return,
            },
        };
        change(&mut draft);
        // The draft moves to the end below, which must not bring another one into view.
        if let Some(file) = file.filter(|file| self.shown_file() == Some(*file)) {
            self.pick(file);
        }
        self.drafts.retain(|draft| draft.file.as_deref() != file);
        self.drafts.push(draft);
        self.drop_unchanged();
    }

    /// A draft that reads the same as its file is no draft, as with the tab's own.
    fn drop_unchanged(&mut self) {
        let saved = &self.saved;
        self.drafts.retain(|draft| {
            !saved.iter().any(|message| {
                Some(&message.file) == draft.file.as_ref()
                    && message.content == draft.content
                    && message.content_type == draft.content_type
            })
        });
    }

    /// The folder is asked for now; its answer goes to [`Self::answered`].
    pub fn reading(&mut self) -> Reading {
        self.reads += 1;
        Reading {
            reads: self.reads,
            writes: self.writes,
        }
    }

    /// The answer to `reading`, and whether to ask again. One that a later read follows is dropped,
    /// and one asked for before a message was written may still have its old text.
    pub fn answered(&mut self, reading: Reading, list: SavedMessageList) -> bool {
        if reading.reads != self.reads {
            return false;
        }
        if reading.writes != self.writes {
            return true;
        }
        self.loaded(list);
        false
    }

    /// The files of a messages folder that moved, with its group or alone, have other paths now.
    /// What was typed into them goes along, or a save would make each a second time.
    fn follow_moved(&mut self, now: &[SavedMessage]) {
        let moved: Vec<(String, String)> = self
            .saved
            .iter()
            .filter(|was| !now.iter().any(|is| is.file == was.file))
            .filter_map(|was| {
                let is = now.iter().find(|is| {
                    is.name == was.name && file_name(&is.file) == file_name(&was.file) && !self.has(&is.file)
                })?;
                Some((was.file.clone(), is.file.clone()))
            })
            .collect();
        for (from, to) in moved {
            if self.picked == Picked::File(from.clone()) {
                self.pick(&to);
            }
            for draft in &mut self.drafts {
                if draft.file.as_ref() == Some(&from) {
                    draft.file = Some(to.clone());
                }
            }
            for saved in &mut self.saved {
                if saved.file == from {
                    saved.file.clone_from(&to);
                }
            }
        }
    }

    /// The folder as the engine read it. A message with unsaved text that changed on disk is in
    /// conflict.
    pub fn loaded(&mut self, list: SavedMessageList) {
        self.follow_moved(&list.messages);
        for draft in &mut self.drafts {
            let file = draft.file.as_deref();
            let was = self.saved.iter().find(|m| Some(m.file.as_str()) == file);
            let is = list.messages.iter().find(|m| Some(m.file.as_str()) == file);
            if let (Some(was), Some(is)) = (was, is)
                && (&was.content, &was.content_type) != (&is.content, &is.content_type)
            {
                draft.conflicted = true;
            }
        }
        self.saved = list.messages;
        self.problems = list.problems;
        for draft in &mut self.drafts {
            if let Some(saved) = self.saved.iter().find(|m| Some(&m.file) == draft.file.as_ref()) {
                draft.name.clone_from(&saved.name);
            }
        }
        self.drop_unchanged();
    }

    /// `file`'s message was written with this format and text, and is `message` now. Its draft is done
    /// unless more was typed meanwhile, which stays unsaved.
    pub fn written(&mut self, file: Option<&str>, content_type: &str, content: &str, message: SavedMessage) {
        let shown = self.shown_file() == file;
        let now = message.file.clone();
        self.drafts.retain(|draft| {
            draft.file.as_deref() != file || draft.content_type != content_type || draft.content != content
        });
        for draft in &mut self.drafts {
            if draft.file.as_deref() == file {
                draft.conflicted = false;
            }
        }
        self.became(file, message);
        if shown {
            self.pick(&now);
        }
    }

    /// `file`'s message is `message` now. It stays the one shown, and its unsaved text goes along.
    fn became(&mut self, file: Option<&str>, message: SavedMessage) {
        self.writes += 1;
        let shown = self.shown_file() == file;
        for draft in &mut self.drafts {
            if draft.file.as_deref() == file {
                draft.file = Some(message.file.clone());
                draft.name.clone_from(&message.name);
            }
        }
        if shown {
            self.pick(&message.file);
        }
        let at = self
            .saved
            .iter()
            .position(|saved| Some(saved.file.as_str()) == file || saved.file == message.file);
        match at {
            Some(at) => self.saved[at] = message,
            None => self.saved.push(message),
        }
        self.drop_unchanged();
    }

    /// `file`'s message has another name, and with it maybe another file.
    pub fn renamed(&mut self, file: &str, message: SavedMessage) {
        self.became(Some(file), message);
    }

    /// A copy was written, which is the one shown now.
    pub fn added(&mut self, message: SavedMessage) {
        let file = message.file.clone();
        self.became(Some(&file), message);
        self.pick(&file);
    }

    pub fn deleted(&mut self, file: Option<&str>) {
        self.writes += 1;
        self.drafts.retain(|draft| draft.file.as_deref() != file);
        self.saved.retain(|message| Some(message.file.as_str()) != file);
        self.picked = Picked::First;
    }

    /// Kept here and not with the document's: saving the request answers nothing about a message.
    pub fn conflicted(&self) -> bool {
        self.drafts.iter().any(|draft| draft.conflicted)
    }

    pub fn keep_mine(&mut self) {
        for draft in &mut self.drafts {
            draft.conflicted = false;
        }
    }

    /// What changed on disk shows as it is there; every other unsaved message stays.
    pub fn take_theirs(&mut self) {
        self.drafts.retain(|draft| !draft.conflicted);
    }

    /// Unsaved messages of an earlier session, before the folder is read.
    pub fn restore(&mut self, drafts: Vec<MessageDraft>) {
        self.drafts = drafts;
    }

    /// What Save writes: whether the draft's file is still there decides between writing and creating.
    pub fn unsaved(&self) -> Vec<MessageDraft> {
        self.drafts
            .iter()
            .filter(|draft| draft.is_work())
            .cloned()
            .map(|mut draft| {
                let gone = draft.file.as_ref().is_some_and(|file| !self.has(file));
                if draft.file.is_none() || gone {
                    draft.name = if draft.name.is_empty() {
                        self.new_name()
                    } else {
                        self.free_name(&draft.name)
                    };
                }
                draft
            })
            .collect()
    }

    /// What Save writes for `file`'s message as it reads now; `None` once nothing in it is unsaved.
    pub fn unsaved_of(&self, file: Option<&str>) -> Option<MessageDraft> {
        self.unsaved().into_iter().find(|draft| draft.file.as_deref() == file)
    }

    /// Whether `draft` has a file to be written to.
    pub fn is_saved(&self, draft: &MessageDraft) -> bool {
        draft.file.as_ref().is_some_and(|file| self.has(file))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(name: &str, content: &str) -> SavedMessage {
        SavedMessage {
            file: format!("messages/{name}.message.yaml"),
            name: name.to_owned(),
            content_type: JSON.to_owned(),
            content: content.to_owned(),
        }
    }

    fn list(messages: Vec<SavedMessage>) -> SavedMessageList {
        SavedMessageList {
            messages,
            problems: Vec::new(),
        }
    }

    fn composer() -> Composer {
        let mut composer = Composer::default();
        composer.loaded(list(vec![message("Subscribe", "{}"), message("Cancel", "[]")]));
        composer
    }

    fn file(name: &str) -> String {
        message(name, "").file
    }

    #[test]
    fn given_nobody_picked_when_shown_then_it_is_the_first_saved_message_or_a_new_one() {
        assert_eq!(composer().shown().name, "Subscribe");
        let empty = Composer::default().shown();
        assert_eq!((empty.file, empty.content_type.as_str()), (None, JSON));
        assert!(!Composer::default().dirty());
    }

    #[test]
    fn given_text_typed_into_a_message_when_another_is_picked_then_it_is_kept_and_unsaved() {
        let mut composer = composer();
        composer.write(Some(&file("Subscribe")), |draft| draft.content = "[1]".to_owned());
        composer.pick(&file("Cancel"));
        assert_eq!(composer.shown().content, "[]");
        assert!(composer.dirty());
        composer.pick(&file("Subscribe"));
        assert_eq!(composer.shown().content, "[1]");
        composer.write(Some(&file("Subscribe")), |draft| draft.content = "{}".to_owned());
        assert!(!composer.dirty());
    }

    #[test]
    fn given_a_new_message_when_it_is_empty_then_it_is_no_unsaved_work() {
        let mut composer = composer();
        composer.pick_new();
        composer.write(None, |draft| draft.content_type = "text".to_owned());
        assert_eq!(composer.shown().content_type, "text");
        assert!(!composer.dirty());
        assert!(composer.unsaved().is_empty());
        composer.write(None, |draft| draft.content = "hi".to_owned());
        assert_eq!(composer.unsaved()[0].name, NEW_MESSAGE);
    }

    #[test]
    fn given_a_new_message_when_written_then_its_file_is_shown_and_the_next_has_a_free_name() {
        let mut composer = composer();
        composer.pick_new();
        composer.write(None, |draft| draft.content = "hi".to_owned());
        composer.written(None, JSON, "hi", message(NEW_MESSAGE, "hi"));
        assert_eq!(composer.shown().file, Some(file(NEW_MESSAGE)));
        assert!(!composer.dirty());
        assert_eq!(composer.new_name(), "New message 2");
    }

    #[test]
    fn given_text_typed_while_its_message_is_saved_when_the_answer_comes_then_it_stays_unsaved() {
        let mut composer = composer();
        let cancel = file("Cancel");
        composer.pick(&cancel);
        composer.write(Some(&cancel), |draft| draft.content = "[1]".to_owned());
        composer.write(Some(&cancel), |draft| draft.content = "[1, 2]".to_owned());
        composer.written(Some(&cancel), JSON, "[1]", message("Cancel", "[1]"));
        assert_eq!(composer.shown().content, "[1, 2]");
        assert!(composer.dirty() && !composer.conflicted());
        composer.written(Some(&cancel), JSON, "[1, 2]", message("Cancel", "[1, 2]"));
        assert!(!composer.dirty());
    }

    #[test]
    fn given_text_typed_while_a_new_message_is_saved_when_it_has_a_file_then_the_text_is_that_files() {
        let mut composer = composer();
        composer.pick_new();
        composer.write(None, |draft| draft.content = "hi".to_owned());
        composer.write(None, |draft| draft.content = "hi there".to_owned());
        composer.written(None, JSON, "hi", message(NEW_MESSAGE, "hi"));
        let unsaved = composer.unsaved();
        assert_eq!(unsaved.len(), 1);
        assert_eq!(
            (
                unsaved[0].file.clone(),
                unsaved[0].name.as_str(),
                unsaved[0].content.as_str()
            ),
            (Some(file(NEW_MESSAGE)), NEW_MESSAGE, "hi there")
        );
        assert_eq!(composer.shown(), unsaved[0]);
    }

    #[test]
    fn given_two_unsaved_messages_when_the_second_is_typed_on_while_the_first_is_saved_then_its_last_text_is_next() {
        let mut composer = composer();
        composer.write(Some(&file("Subscribe")), |draft| draft.content = "1".to_owned());
        composer.write(Some(&file("Cancel")), |draft| draft.content = "2".to_owned());
        composer.write(Some(&file("Cancel")), |draft| draft.content = "23".to_owned());
        composer.written(Some(&file("Subscribe")), JSON, "1", message("Subscribe", "1"));
        assert_eq!(composer.unsaved_of(Some(&file("Subscribe"))), None);
        assert_eq!(composer.unsaved_of(Some(&file("Cancel"))).unwrap().content, "23");
    }

    #[test]
    fn given_an_answer_asked_for_before_a_write_when_it_comes_after_then_the_folder_is_read_again() {
        let mut composer = composer();
        let old = composer.reading();
        composer.write(Some(&file("Cancel")), |draft| draft.content = "[1]".to_owned());
        composer.written(Some(&file("Cancel")), JSON, "[1]", message("Cancel", "[1]"));
        assert!(composer.answered(old, list(vec![message("Cancel", "[]")])));
        assert_eq!(composer.saved()[1].content, "[1]");
        let again = composer.reading();
        assert!(!composer.answered(again, list(vec![message("Cancel", "[1]")])));
        assert_eq!(composer.saved().len(), 1);
    }

    #[test]
    fn given_two_reads_when_the_first_answers_last_then_the_second_stands() {
        let mut composer = composer();
        let (first, second) = (composer.reading(), composer.reading());
        assert!(!composer.answered(second, list(vec![message("Cancel", "new")])));
        assert!(!composer.answered(first, list(vec![message("Cancel", "old")])));
        assert_eq!(composer.saved()[0].content, "new");
    }

    #[test]
    fn given_unsaved_text_when_the_folder_moves_then_it_is_the_moved_files_and_no_second_message() {
        let mut composer = composer();
        composer.pick(&file("Cancel"));
        composer.write(Some(&file("Cancel")), |draft| draft.content = "[1]".to_owned());
        let moved = |name: &str, content: &str| SavedMessage {
            file: format!("trades/{}", file(name)),
            ..message(name, content)
        };
        composer.loaded(list(vec![moved("Subscribe", "{}"), moved("Cancel", "[]")]));
        let unsaved = composer.unsaved();
        assert_eq!(unsaved.len(), 1);
        assert_eq!(unsaved[0].file, Some(moved("Cancel", "").file));
        assert!(composer.is_saved(&unsaved[0]) && !composer.conflicted());
        assert_eq!(composer.shown(), unsaved[0]);
    }

    #[test]
    fn given_unsaved_text_when_the_file_changes_on_disk_then_it_is_a_conflict_and_the_text_stays() {
        let mut composer = composer();
        composer.write(Some(&file("Cancel")), |draft| draft.content = "[1]".to_owned());
        composer.loaded(list(vec![message("Subscribe", "9"), message("Cancel", "[]")]));
        assert!(!composer.conflicted());
        composer.loaded(list(vec![message("Cancel", "[2]")]));
        assert!(composer.conflicted());
        assert_eq!(composer.drafts()[0].content, "[1]");
        composer.take_theirs();
        assert!(!composer.dirty());
        composer.pick(&file("Cancel"));
        assert_eq!(composer.shown().content, "[2]");
    }

    #[test]
    fn given_two_unsaved_messages_when_one_changes_on_disk_then_theirs_takes_that_one_alone() {
        let mut composer = composer();
        composer.write(Some(&file("Subscribe")), |draft| draft.content = "mine".to_owned());
        composer.write(Some(&file("Cancel")), |draft| draft.content = "[1]".to_owned());
        composer.loaded(list(vec![message("Subscribe", "{}"), message("Cancel", "[2]")]));
        composer.take_theirs();
        composer.pick(&file("Cancel"));
        assert_eq!(composer.shown().content, "[2]");
        composer.pick(&file("Subscribe"));
        assert_eq!(composer.shown().content, "mine");
    }

    #[test]
    fn given_unsaved_text_when_its_file_is_gone_then_save_creates_it_again() {
        let mut composer = composer();
        composer.write(Some(&file("Cancel")), |draft| draft.content = "[1]".to_owned());
        composer.loaded(list(vec![message("Subscribe", "{}")]));
        let unsaved = composer.unsaved();
        assert_eq!((unsaved.len(), unsaved[0].name.as_str()), (1, "Cancel"));
        assert!(!composer.is_saved(&unsaved[0]));
    }

    #[test]
    fn given_unsaved_text_nobody_picked_when_every_file_goes_then_it_is_shown_and_stays_in_the_list() {
        let mut composer = composer();
        composer.write(Some(&file("Subscribe")), |draft| draft.content = "[1]".to_owned());
        composer.loaded(list(vec![message("Cancel", "[]")]));
        assert_eq!(composer.shown().content, "[1]");
        composer.loaded(list(Vec::new()));
        assert_eq!(composer.shown().content, "[1]");
        composer.pick_new();
        assert_eq!(composer.shown().content, "");
        let subscribe = file("Subscribe");
        assert_eq!(composer.listed(), [(subscribe.as_str(), "Subscribe", JSON)]);
        composer.pick(&subscribe);
        assert_eq!(composer.shown().content, "[1]");
    }

    #[test]
    fn given_two_unsaved_messages_without_a_file_when_one_is_typed_into_then_it_stays_the_one_shown() {
        let mut composer = Composer::default();
        let drafts = ["Subscribe", "Cancel"].map(|name| MessageDraft::from(&message(name, "[]")));
        composer.restore(drafts.to_vec());
        composer.loaded(list(Vec::new()));
        composer.write(Some(&file("Subscribe")), |draft| draft.content = "[1]".to_owned());
        assert_eq!(composer.shown().name, "Subscribe");
        composer.write(Some(&file("Cancel")), |draft| draft.content = "[2]".to_owned());
        assert_eq!(composer.shown().content, "[1]");
    }

    #[test]
    fn given_a_shown_message_whose_file_is_gone_when_saved_again_then_it_is_still_the_one_shown() {
        let mut composer = composer();
        composer.write(Some(&file("Cancel")), |draft| draft.content = "[1]".to_owned());
        composer.loaded(list(vec![message("Subscribe", "{}")]));
        composer.written(Some(&file("Cancel")), JSON, "[1]", message("Cancel", "[1]"));
        assert_eq!(composer.shown().name, "Cancel");
        assert!(!composer.dirty());
        let names: Vec<&str> = composer.listed().iter().map(|(_, name, _)| *name).collect();
        assert_eq!(names, ["Subscribe", "Cancel"]);
    }

    #[test]
    fn given_unsaved_text_when_the_message_is_renamed_then_the_text_goes_along() {
        let mut composer = composer();
        composer.pick(&file("Cancel"));
        composer.write(Some(&file("Cancel")), |draft| draft.content = "[1]".to_owned());
        composer.renamed(&file("Cancel"), message("Stop", "[]"));
        let shown = composer.shown();
        assert_eq!((shown.name.as_str(), shown.content.as_str()), ("Stop", "[1]"));
        assert_eq!(composer.saved().len(), 2);
    }

    #[test]
    fn given_a_message_when_deleted_then_the_first_one_left_is_shown() {
        let mut composer = composer();
        composer.pick(&file("Cancel"));
        composer.write(Some(&file("Cancel")), |draft| draft.content = "[1]".to_owned());
        composer.deleted(Some(&file("Cancel")));
        assert_eq!(composer.shown().name, "Subscribe");
        assert!(!composer.dirty());
    }

    #[test]
    fn given_drafts_of_an_earlier_session_when_the_folder_is_read_then_they_lie_over_it() {
        let mut composer = Composer::default();
        let draft = MessageDraft {
            content: "[1]".to_owned(),
            ..MessageDraft::from(&message("Cancel", ""))
        };
        composer.restore(vec![draft, MessageDraft::from(&message("Subscribe", "{}"))]);
        composer.loaded(list(vec![message("Subscribe", "{}"), message("Cancel", "[]")]));
        assert!(!composer.conflicted());
        assert_eq!(composer.drafts().len(), 1);
    }

    #[test]
    fn given_binary_text_when_counted_then_it_is_its_bytes_or_nothing() {
        let cases = [
            ("hex", "0a 06\n6f", Some(3)),
            ("hex", "0a0", None),
            ("hex", "zz", None),
            ("hex", "", Some(0)),
            ("hex", "0a {{id}}", None),
            ("base64", "aGVsbG8=", Some(5)),
            ("base64", "aGk=\naGk", None),
            ("base64", "aGk", Some(2)),
            ("base64", "a?", None),
            ("json", "{}", None),
        ];
        for (format, content, expected) in cases {
            assert_eq!(byte_count(format, content), expected, "{format} {content}");
        }
    }
}
