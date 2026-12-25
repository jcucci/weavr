//! Input handling and command parsing.
//!
//! This module provides types and utilities for managing input modes,
//! parsing vim-style commands, and tracking multi-key sequences.

use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyModifiers};

/// Input mode, command buffer, key sequences, dialogs, and edit state.
#[derive(Debug, Default)]
pub(crate) struct CommandState {
    /// Current input mode.
    pub(crate) input_mode: InputMode,
    /// Command buffer for command mode.
    pub(crate) command_buffer: String,
    /// Tracker for multi-key sequences (e.g., 'gg').
    pub(crate) key_sequence: KeySequence,
    /// Currently active dialog, if any.
    pub(crate) active_dialog: Option<Dialog>,
    /// Content pending for external editor (Phase 7).
    pub(crate) editor_pending: Option<String>,
    /// State for inline edit mode (None when not editing).
    pub(crate) edit_state: Option<EditState>,
}

/// The current input mode of the application.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InputMode {
    /// Normal mode - standard keybindings active.
    #[default]
    Normal,
    /// Command mode - typing a vim-style command (e.g., `:w`).
    Command,
    /// Dialog mode - a modal dialog is open.
    Dialog,
    /// Edit mode - inline text editing in the result pane.
    Edit,
}

/// Sub-mode within edit mode (vim-style normal vs insert).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EditSubMode {
    /// Normal sub-mode: vim navigation keys active.
    #[default]
    Normal,
    /// Insert sub-mode: typing inserts text at cursor.
    Insert,
}

/// State for the inline text editor in the result pane.
#[derive(Debug, Clone)]
pub struct EditState {
    /// Text buffer split by newlines.
    pub lines: Vec<String>,
    /// 0-based cursor row.
    pub cursor_row: usize,
    /// 0-based cursor column (byte offset within line).
    pub cursor_col: usize,
    /// Vertical scroll offset for long content.
    pub scroll_offset: usize,
    /// Current sub-mode (normal vs insert).
    pub sub_mode: EditSubMode,
    /// Pending key for multi-key sequences (e.g., `dd`).
    pub pending_key: Option<char>,
}

impl EditState {
    /// Creates a new edit state from content string.
    #[must_use]
    pub fn new(content: &str) -> Self {
        let lines: Vec<String> = if content.is_empty() {
            vec![String::new()]
        } else {
            content.lines().map(String::from).collect()
        };
        Self {
            lines,
            cursor_row: 0,
            cursor_col: 0,
            scroll_offset: 0,
            sub_mode: EditSubMode::Insert,
            pending_key: None,
        }
    }

    /// Joins the lines back into a single string.
    #[must_use]
    pub fn content(&self) -> String {
        self.lines.join("\n")
    }

    /// Inserts a character at the cursor position.
    pub fn insert_char(&mut self, c: char) {
        let line = &mut self.lines[self.cursor_row];
        if self.cursor_col >= line.len() {
            line.push(c);
            self.cursor_col = line.len();
        } else {
            line.insert(self.cursor_col, c);
            self.cursor_col += c.len_utf8();
        }
    }

    /// Deletes the character under the cursor.
    pub fn delete_char(&mut self) {
        let line = &self.lines[self.cursor_row];
        if self.cursor_col < line.len() {
            let c = self.lines[self.cursor_row].as_bytes()[self.cursor_col];
            let char_len = utf8_char_len(c);
            self.lines[self.cursor_row].drain(self.cursor_col..self.cursor_col + char_len);
        } else if self.cursor_row + 1 < self.lines.len() {
            // Join with next line
            let next = self.lines.remove(self.cursor_row + 1);
            self.lines[self.cursor_row].push_str(&next);
        }
    }

    /// Deletes the character before the cursor (backspace).
    pub fn backspace(&mut self) {
        if self.cursor_col > 0 {
            // Find the start of the previous character
            let line = &self.lines[self.cursor_row];
            let prev_boundary = prev_char_boundary(line, self.cursor_col);
            self.lines[self.cursor_row].drain(prev_boundary..self.cursor_col);
            self.cursor_col = prev_boundary;
        } else if self.cursor_row > 0 {
            // Join with previous line
            let current = self.lines.remove(self.cursor_row);
            self.cursor_row -= 1;
            self.cursor_col = self.lines[self.cursor_row].len();
            self.lines[self.cursor_row].push_str(&current);
        }
    }

    /// Inserts a newline at the cursor position.
    pub fn newline(&mut self) {
        let rest = self.lines[self.cursor_row].split_off(self.cursor_col);
        self.cursor_row += 1;
        self.lines.insert(self.cursor_row, rest);
        self.cursor_col = 0;
    }

    /// Moves cursor up one row.
    pub fn move_up(&mut self) {
        if self.cursor_row > 0 {
            self.cursor_row -= 1;
            self.clamp_cursor_col();
        }
    }

    /// Moves cursor down one row.
    pub fn move_down(&mut self) {
        if self.cursor_row + 1 < self.lines.len() {
            self.cursor_row += 1;
            self.clamp_cursor_col();
        }
    }

    /// Moves cursor left one character.
    pub fn move_left(&mut self) {
        if self.cursor_col > 0 {
            let line = &self.lines[self.cursor_row];
            self.cursor_col = prev_char_boundary(line, self.cursor_col);
        }
    }

    /// Moves cursor right one character.
    pub fn move_right(&mut self) {
        let line = &self.lines[self.cursor_row];
        if self.cursor_col < line.len() {
            let c = line.as_bytes()[self.cursor_col];
            self.cursor_col += utf8_char_len(c);
        }
    }

    /// Moves cursor to the start of the current line.
    pub fn move_to_line_start(&mut self) {
        self.cursor_col = 0;
    }

    /// Moves cursor to the end of the current line.
    pub fn move_to_line_end(&mut self) {
        self.cursor_col = self.lines[self.cursor_row].len();
    }

    /// Moves cursor forward one word.
    pub fn move_word_forward(&mut self) {
        let line = &self.lines[self.cursor_row];
        let bytes = line.as_bytes();
        let len = bytes.len();
        if self.cursor_col >= len {
            // Move to next line if possible
            if self.cursor_row + 1 < self.lines.len() {
                self.cursor_row += 1;
                self.cursor_col = 0;
            }
            return;
        }
        // Skip non-whitespace
        let mut pos = self.cursor_col;
        while pos < len && !bytes[pos].is_ascii_whitespace() {
            pos += utf8_char_len(bytes[pos]);
        }
        // Skip whitespace
        while pos < len && bytes[pos].is_ascii_whitespace() {
            pos += 1;
        }
        self.cursor_col = pos;
    }

    /// Moves cursor backward one word.
    pub fn move_word_back(&mut self) {
        if self.cursor_col == 0 {
            if self.cursor_row > 0 {
                self.cursor_row -= 1;
                self.cursor_col = self.lines[self.cursor_row].len();
            }
            return;
        }
        let line = &self.lines[self.cursor_row];
        let mut pos = self.cursor_col;
        // Skip whitespace backwards, stepping by char boundaries
        while pos > 0 {
            let prev = prev_char_boundary(line, pos);
            if !line.as_bytes()[prev].is_ascii_whitespace() {
                break;
            }
            pos = prev;
        }
        // Skip non-whitespace backwards, stepping by char boundaries
        while pos > 0 {
            let prev = prev_char_boundary(line, pos);
            if line.as_bytes()[prev].is_ascii_whitespace() {
                break;
            }
            pos = prev;
        }
        self.cursor_col = pos;
    }

    /// Deletes the current line.
    pub fn delete_line(&mut self) {
        if self.lines.len() > 1 {
            self.lines.remove(self.cursor_row);
            if self.cursor_row >= self.lines.len() {
                self.cursor_row = self.lines.len() - 1;
            }
        } else {
            self.lines[0].clear();
        }
        self.clamp_cursor_col();
    }

    /// Opens a new line below the cursor and enters insert mode.
    pub fn open_line_below(&mut self) {
        self.cursor_row += 1;
        self.lines.insert(self.cursor_row, String::new());
        self.cursor_col = 0;
        self.sub_mode = EditSubMode::Insert;
    }

    /// Opens a new line above the cursor and enters insert mode.
    pub fn open_line_above(&mut self) {
        self.lines.insert(self.cursor_row, String::new());
        self.cursor_col = 0;
        self.sub_mode = EditSubMode::Insert;
    }

    /// Enters insert mode at the cursor position.
    pub fn enter_insert(&mut self) {
        self.sub_mode = EditSubMode::Insert;
    }

    /// Enters insert mode after the cursor position.
    pub fn enter_insert_after(&mut self) {
        let line = &self.lines[self.cursor_row];
        if self.cursor_col < line.len() {
            let c = line.as_bytes()[self.cursor_col];
            self.cursor_col += utf8_char_len(c);
        }
        self.sub_mode = EditSubMode::Insert;
    }

    /// Enters insert mode at the end of the current line.
    pub fn enter_insert_end(&mut self) {
        self.cursor_col = self.lines[self.cursor_row].len();
        self.sub_mode = EditSubMode::Insert;
    }

    /// Switches to normal sub-mode.
    pub fn enter_normal(&mut self) {
        self.sub_mode = EditSubMode::Normal;
        // In vim, cursor moves back one position when entering normal mode
        if self.cursor_col > 0 {
            let line = &self.lines[self.cursor_row];
            self.cursor_col = prev_char_boundary(line, self.cursor_col);
        }
    }

    /// Clamps cursor column to the current line length.
    fn clamp_cursor_col(&mut self) {
        let max = self.lines[self.cursor_row].len();
        if self.cursor_col > max {
            self.cursor_col = max;
        }
    }

    /// Ensures the cursor is visible within the given viewport height.
    pub fn ensure_cursor_visible(&mut self, viewport_height: usize) {
        if viewport_height == 0 {
            return;
        }
        if self.cursor_row < self.scroll_offset {
            self.scroll_offset = self.cursor_row;
        } else if self.cursor_row >= self.scroll_offset + viewport_height {
            self.scroll_offset = self.cursor_row - viewport_height + 1;
        }
    }
}

/// Returns the byte length of a UTF-8 character from its first byte.
fn utf8_char_len(first_byte: u8) -> usize {
    match first_byte {
        0xC0..=0xDF => 2,
        0xE0..=0xEF => 3,
        0xF0..=0xFF => 4,
        _ => 1,
    }
}

/// Finds the previous character boundary in a string.
fn prev_char_boundary(s: &str, pos: usize) -> usize {
    let mut p = pos.saturating_sub(1);
    while p > 0 && !s.is_char_boundary(p) {
        p -= 1;
    }
    p
}

use weavr_core::BothOrder;

/// The type of dialog currently open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Dialog {
    /// Help overlay showing keybindings (with scroll state).
    Help(HelpState),
    /// `AcceptBoth` options configuration dialog.
    AcceptBothOptions(AcceptBothOptionsState),
    /// AI explanation overlay.
    AiExplanation(String),
    /// External proposal rationale / stale warning overlay.
    ProposalExplanation(ProposalExplanationState),
    /// Staging prompt shown on `:wq` when `stage_prompt` is enabled.
    StagingPrompt,
    /// File list dialog for multi-file navigation.
    FileList(FileListState),
}

/// Display data for the external proposal explanation overlay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProposalExplanationState {
    /// Strategy name (e.g. `"manual"`, `"left"`, `"ast"`).
    pub strategy: String,
    /// Optional confidence score (`0..=100`).
    pub confidence: Option<u8>,
    /// Optional rationale text from the manifest.
    pub rationale: Option<String>,
    /// Present when the proposal was flagged stale: `(expected_hash, actual_hash)`.
    pub stale_hashes: Option<(String, String)>,
    /// Vertical scroll offset (in lines).
    pub scroll: usize,
}

/// Sub-mode for the file list dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FileListMode {
    /// Normal navigation mode.
    #[default]
    Navigate,
    /// Search/filter mode — keystrokes append to the search query.
    Search,
}

/// Sort order for the file list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FileListSort {
    /// Sort by file path (default).
    #[default]
    Path,
    /// Sort by number of unresolved conflicts (descending).
    ConflictCount,
    /// Sort by file extension.
    FileType,
}

impl FileListSort {
    /// Returns the display label for this sort variant.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Path => "path",
            Self::ConflictCount => "conflicts",
            Self::FileType => "type",
        }
    }

    /// Cycles to the next sort variant.
    #[must_use]
    pub fn next(self) -> Self {
        match self {
            Self::Path => Self::ConflictCount,
            Self::ConflictCount => Self::FileType,
            Self::FileType => Self::Path,
        }
    }
}

/// Filter predicate for the file list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FileListFilter {
    /// Show all files.
    #[default]
    All,
    /// Show only files with unresolved hunks.
    Unresolved,
    /// Show only fully-resolved files.
    Resolved,
}

impl FileListFilter {
    /// Returns the display label for this filter variant.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Unresolved => "unresolved",
            Self::Resolved => "resolved",
        }
    }

    /// Cycles to the next filter variant.
    #[must_use]
    pub fn next(self) -> Self {
        match self {
            Self::All => Self::Unresolved,
            Self::Unresolved => Self::Resolved,
            Self::Resolved => Self::All,
        }
    }
}

/// State for the file list dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileListState {
    /// Index into `filtered_indices` (not the workspace file list).
    pub selected_index: usize,
    /// Maps display row → workspace file index.
    pub filtered_indices: Vec<usize>,
    /// Current interaction mode.
    pub mode: FileListMode,
    /// Current search/filter query.
    pub search_query: String,
    /// Current sort order.
    pub sort: FileListSort,
    /// Current filter predicate.
    pub filter: FileListFilter,
}

/// State for the scrollable help dialog.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HelpState {
    /// Vertical scroll offset (in lines).
    pub scroll: usize,
}

/// State for the `AcceptBoth` options dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcceptBothOptionsState {
    /// Order of content combination.
    pub order: BothOrder,
    /// Remove duplicate lines.
    pub deduplicate: bool,
    /// Currently focused field (0 = order, 1 = deduplicate).
    pub focused_field: usize,
}

impl Default for AcceptBothOptionsState {
    fn default() -> Self {
        Self {
            order: BothOrder::LeftThenRight,
            deduplicate: false,
            focused_field: 0,
        }
    }
}

/// A parsed vim-style command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Write/save the file (`:w`).
    Write,
    /// Write and stage the file (`:wa`).
    WriteAndStage,
    /// Quit the application (`:q`).
    Quit,
    /// Write and quit (`:wq` or `:x`).
    WriteQuit,
    /// Write with unresolved hunks, preserving conflict markers (`:w!`).
    WritePartial,
    /// Write with unresolved hunks and quit (`:wq!`).
    WritePartialQuit,
    /// Force quit without saving (`:q!`).
    ForceQuit,
    /// Show help (`:help`).
    Help,
    /// Go to next file (`:n`, `:next`).
    NextFile,
    /// Go to previous file (`:prev`).
    PrevFile,
    /// Show file list (`:files`).
    ShowFileList,
    /// Jump to a specific file by 1-indexed number (`:file N`), stored 0-indexed.
    GoToFile(usize),
    /// Accept all remaining valid proposals in the current file (`:accept-all`).
    AcceptAllProposals,
    /// Unknown or invalid command.
    Unknown(String),
}

impl Command {
    /// Parses a command string into a Command variant.
    ///
    /// The input should not include the leading `:`.
    #[must_use]
    pub fn parse(input: &str) -> Self {
        let trimmed = input.trim();
        match trimmed {
            "w" => Self::Write,
            "wa" => Self::WriteAndStage,
            "q" => Self::Quit,
            "wq" | "x" => Self::WriteQuit,
            "w!" => Self::WritePartial,
            "wq!" => Self::WritePartialQuit,
            "q!" => Self::ForceQuit,
            "help" => Self::Help,
            "n" | "next" => Self::NextFile,
            "prev" => Self::PrevFile,
            "files" => Self::ShowFileList,
            "accept-all" => Self::AcceptAllProposals,
            other => {
                // Check for `:file N` pattern
                if let Some(num_str) = other
                    .strip_prefix("file ")
                    .or_else(|| other.strip_prefix("file\t"))
                {
                    if let Ok(n) = num_str.trim().parse::<usize>() {
                        if n >= 1 {
                            return Self::GoToFile(n - 1); // Convert 1-indexed to 0-indexed
                        }
                    }
                    return Self::Unknown(other.to_string());
                }
                Self::Unknown(other.to_string())
            }
        }
    }

    /// Returns a description of the command for error messages.
    #[must_use]
    pub fn description(&self) -> &str {
        match self {
            Self::Write => "write",
            Self::WritePartial => "write (partial)",
            Self::WritePartialQuit => "write (partial) and quit",
            Self::WriteAndStage => "write and stage",
            Self::Quit => "quit",
            Self::WriteQuit => "write and quit",
            Self::ForceQuit => "force quit",
            Self::Help => "help",
            Self::NextFile => "next file",
            Self::PrevFile => "previous file",
            Self::ShowFileList => "file list",
            Self::GoToFile(_) => "go to file",
            Self::AcceptAllProposals => "accept all proposals",
            Self::Unknown(_) => "unknown command",
        }
    }
}

/// Tracks pending keys for multi-key sequence detection (e.g., 'gg').
#[derive(Debug, Clone, Default)]
pub struct KeySequence {
    pending: Vec<(KeyCode, KeyModifiers, Instant)>,
}

impl KeySequence {
    /// Creates a new empty key sequence tracker.
    #[must_use]
    pub fn new() -> Self {
        Self {
            pending: Vec::new(),
        }
    }

    /// Sets a pending key for sequence detection (single key, no modifiers).
    pub fn set(&mut self, key: KeyCode) {
        self.pending.clear();
        self.pending.push((key, KeyModifiers::NONE, Instant::now()));
    }

    /// Checks if a pending key matches and is within the timeout.
    /// Returns true if there's a matching pending key that hasn't expired.
    /// Clears the pending key if it has expired.
    pub fn check(&mut self, expected: KeyCode, timeout: Duration) -> bool {
        if self.pending.len() == 1 {
            let (key, _, timestamp) = self.pending[0];
            if timestamp.elapsed() > timeout {
                self.pending.clear();
                return false;
            }
            return key == expected;
        }
        false
    }

    /// Pushes a key onto the pending buffer.
    pub fn push(&mut self, code: KeyCode, mods: KeyModifiers) {
        self.pending.push((code, mods, Instant::now()));
    }

    /// Returns the pending keys as `(KeyCode, KeyModifiers)` pairs,
    /// checking that no key has timed out. If any key has expired,
    /// clears the buffer and returns an empty vec.
    pub fn pending_keys(&mut self, timeout: Duration) -> Vec<(KeyCode, KeyModifiers)> {
        if let Some((_, _, timestamp)) = self.pending.first() {
            if timestamp.elapsed() > timeout {
                self.pending.clear();
                return Vec::new();
            }
        }
        self.pending
            .iter()
            .map(|(code, mods, _)| (*code, *mods))
            .collect()
    }

    /// Returns true if there are pending keys.
    #[must_use]
    pub fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    /// Drains and returns all pending keys as `(KeyCode, KeyModifiers)` pairs.
    pub fn drain(&mut self) -> Vec<(KeyCode, KeyModifiers)> {
        self.pending
            .drain(..)
            .map(|(code, mods, _)| (code, mods))
            .collect()
    }

    /// Clears any pending key sequence.
    pub fn clear(&mut self) {
        self.pending.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_write() {
        assert_eq!(Command::parse("w"), Command::Write);
        assert_eq!(Command::parse("  w  "), Command::Write);
    }

    #[test]
    fn parse_write_and_stage() {
        assert_eq!(Command::parse("wa"), Command::WriteAndStage);
        assert_eq!(Command::parse("  wa  "), Command::WriteAndStage);
    }

    #[test]
    fn parse_quit() {
        assert_eq!(Command::parse("q"), Command::Quit);
    }

    #[test]
    fn parse_write_quit() {
        assert_eq!(Command::parse("wq"), Command::WriteQuit);
        assert_eq!(Command::parse("x"), Command::WriteQuit);
    }

    #[test]
    fn parse_w_bang() {
        assert_eq!(Command::parse("w!"), Command::WritePartial);
        assert_eq!(Command::parse("  w!  "), Command::WritePartial);
    }

    #[test]
    fn parse_wq_bang() {
        assert_eq!(Command::parse("wq!"), Command::WritePartialQuit);
        assert_eq!(Command::parse("  wq!  "), Command::WritePartialQuit);
    }

    #[test]
    fn parse_force_quit() {
        assert_eq!(Command::parse("q!"), Command::ForceQuit);
    }

    #[test]
    fn parse_help() {
        assert_eq!(Command::parse("help"), Command::Help);
        assert_eq!(Command::parse("  help  "), Command::Help);
    }

    #[test]
    fn parse_next_file() {
        assert_eq!(Command::parse("n"), Command::NextFile);
        assert_eq!(Command::parse("next"), Command::NextFile);
        assert_eq!(Command::parse("  n  "), Command::NextFile);
    }

    #[test]
    fn parse_prev_file() {
        assert_eq!(Command::parse("prev"), Command::PrevFile);
        assert_eq!(Command::parse("  prev  "), Command::PrevFile);
    }

    #[test]
    fn parse_show_file_list() {
        assert_eq!(Command::parse("files"), Command::ShowFileList);
        assert_eq!(Command::parse("  files  "), Command::ShowFileList);
    }

    #[test]
    fn parse_go_to_file() {
        // 1-indexed input -> 0-indexed storage
        assert_eq!(Command::parse("file 1"), Command::GoToFile(0));
        assert_eq!(Command::parse("file 3"), Command::GoToFile(2));
        assert_eq!(Command::parse("  file 2  "), Command::GoToFile(1));
    }

    #[test]
    fn parse_go_to_file_zero_is_invalid() {
        assert_eq!(
            Command::parse("file 0"),
            Command::Unknown("file 0".to_string())
        );
    }

    #[test]
    fn parse_go_to_file_non_numeric_is_unknown() {
        assert_eq!(
            Command::parse("file abc"),
            Command::Unknown("file abc".to_string())
        );
    }

    #[test]
    fn parse_accept_all() {
        assert_eq!(Command::parse("accept-all"), Command::AcceptAllProposals);
        assert_eq!(
            Command::parse("  accept-all  "),
            Command::AcceptAllProposals
        );
    }

    #[test]
    fn parse_unknown() {
        assert_eq!(Command::parse("foo"), Command::Unknown("foo".to_string()));
        assert_eq!(Command::parse(""), Command::Unknown(String::new()));
    }

    #[test]
    fn input_mode_default_is_normal() {
        assert_eq!(InputMode::default(), InputMode::Normal);
    }

    #[test]
    fn key_sequence_new_is_empty() {
        let seq = KeySequence::new();
        assert!(seq.pending.is_empty());
    }

    #[test]
    fn key_sequence_set_and_check() {
        let mut seq = KeySequence::new();
        let timeout = Duration::from_millis(500);

        // Initially no pending key
        assert!(!seq.check(KeyCode::Char('g'), timeout));

        // Set a pending key
        seq.set(KeyCode::Char('g'));

        // Check matching key returns true
        assert!(seq.check(KeyCode::Char('g'), timeout));

        // Check non-matching key returns false
        assert!(!seq.check(KeyCode::Char('x'), timeout));
    }

    #[test]
    fn key_sequence_clear() {
        let mut seq = KeySequence::new();
        let timeout = Duration::from_millis(500);

        seq.set(KeyCode::Char('g'));
        assert!(seq.check(KeyCode::Char('g'), timeout));

        seq.clear();
        assert!(!seq.check(KeyCode::Char('g'), timeout));
    }

    #[test]
    fn key_sequence_default() {
        let seq = KeySequence::default();
        assert!(seq.pending.is_empty());
    }

    #[test]
    fn key_sequence_push_and_drain() {
        let mut seq = KeySequence::new();
        seq.push(KeyCode::Char('g'), KeyModifiers::NONE);
        assert!(seq.has_pending());
        let keys = seq.drain();
        assert_eq!(keys.len(), 1);
        assert!(!seq.has_pending());
    }

    #[test]
    fn key_sequence_pending_keys_respects_timeout() {
        let mut seq = KeySequence::new();
        seq.push(KeyCode::Char('g'), KeyModifiers::NONE);
        // With a long timeout, keys should be available
        let keys = seq.pending_keys(Duration::from_secs(10));
        assert_eq!(keys.len(), 1);
    }

    // --- EditState tests ---

    #[test]
    fn edit_state_new_from_content() {
        let state = EditState::new("hello\nworld");
        assert_eq!(state.lines, vec!["hello", "world"]);
        assert_eq!(state.cursor_row, 0);
        assert_eq!(state.cursor_col, 0);
        assert_eq!(state.sub_mode, EditSubMode::Insert);
    }

    #[test]
    fn edit_state_new_empty() {
        let state = EditState::new("");
        assert_eq!(state.lines, vec![""]);
    }

    #[test]
    fn edit_state_content_roundtrip() {
        let state = EditState::new("hello\nworld");
        assert_eq!(state.content(), "hello\nworld");
    }

    #[test]
    fn edit_state_insert_char() {
        let mut state = EditState::new("hllo");
        state.cursor_col = 1;
        state.insert_char('e');
        assert_eq!(state.lines[0], "hello");
        assert_eq!(state.cursor_col, 2);
    }

    #[test]
    fn edit_state_backspace() {
        let mut state = EditState::new("hello");
        state.cursor_col = 5;
        state.backspace();
        assert_eq!(state.lines[0], "hell");
        assert_eq!(state.cursor_col, 4);
    }

    #[test]
    fn edit_state_backspace_joins_lines() {
        let mut state = EditState::new("hello\nworld");
        state.cursor_row = 1;
        state.cursor_col = 0;
        state.backspace();
        assert_eq!(state.lines, vec!["helloworld"]);
        assert_eq!(state.cursor_row, 0);
        assert_eq!(state.cursor_col, 5);
    }

    #[test]
    fn edit_state_newline_splits_line() {
        let mut state = EditState::new("helloworld");
        state.cursor_col = 5;
        state.newline();
        assert_eq!(state.lines, vec!["hello", "world"]);
        assert_eq!(state.cursor_row, 1);
        assert_eq!(state.cursor_col, 0);
    }

    #[test]
    fn edit_state_delete_char_joins_with_next() {
        let mut state = EditState::new("hello\nworld");
        state.cursor_col = 5; // at end of "hello"
        state.delete_char();
        assert_eq!(state.lines, vec!["helloworld"]);
    }

    #[test]
    fn edit_state_delete_line() {
        let mut state = EditState::new("a\nb\nc");
        state.delete_line();
        assert_eq!(state.lines, vec!["b", "c"]);
    }

    #[test]
    fn edit_state_move_word_back_ascii() {
        let mut state = EditState::new("hello world foo");
        state.cursor_col = 15; // end
        state.move_word_back();
        assert_eq!(state.cursor_col, 12); // start of "foo"
        state.move_word_back();
        assert_eq!(state.cursor_col, 6); // start of "world"
    }

    #[test]
    fn edit_state_enter_normal_moves_cursor_back() {
        let mut state = EditState::new("hello");
        state.cursor_col = 3;
        state.enter_normal();
        assert_eq!(state.sub_mode, EditSubMode::Normal);
        assert_eq!(state.cursor_col, 2);
    }

    #[test]
    fn edit_state_open_line_below() {
        let mut state = EditState::new("hello");
        state.sub_mode = EditSubMode::Normal;
        state.open_line_below();
        assert_eq!(state.lines, vec!["hello", ""]);
        assert_eq!(state.cursor_row, 1);
        assert_eq!(state.sub_mode, EditSubMode::Insert);
    }
}
