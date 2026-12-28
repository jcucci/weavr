//! Enclosing symbol and scope extraction for conflict hunks.
//!
//! Uses the crate's existing AST parsers (`syn` for Rust, `tree-sitter` for
//! C#, TypeScript, and Go) on a line-preserving clean reconstruction of a
//! conflicted file to identify the enclosing symbol path, declaration header,
//! and 1-indexed line span for each conflict hunk.
//!
//! Unsupported languages, disabled language features, and unparsable files
//! gracefully return `None` without failing inspection.

#[cfg(feature = "csharp")]
mod csharp;
#[cfg(feature = "go")]
mod go;
#[cfg(feature = "rust")]
mod rust;
#[cfg(feature = "typescript")]
mod typescript;

use serde::{Deserialize, Serialize};
use weavr_core::{Language, MergeSession};

#[cfg(any(
    feature = "rust",
    feature = "csharp",
    feature = "typescript",
    feature = "go"
))]
use weavr_core::Segment;

/// Maximum character length for a normalized declaration signature.
#[cfg(any(
    feature = "rust",
    feature = "csharp",
    feature = "typescript",
    feature = "go"
))]
const MAX_SIGNATURE_LEN: usize = 256;

/// Enclosing symbol and scope metadata for a conflict hunk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnclosingScope {
    /// Qualified symbol path of the enclosing declaration(s)
    /// (e.g., `"calculate_fee"` or `"impl MergeSession > apply_partial"`).
    pub symbol: String,
    /// Compact declaration header / signature
    /// (e.g., `"impl MergeSession > pub fn apply_partial(&mut self) -> Result<PartialApplyResult, ApplyError>"`).
    pub signature: String,
    /// 1-indexed start line of the innermost enclosing scope in the file.
    pub start_line: usize,
    /// 1-indexed end line of the innermost enclosing scope in the file.
    pub end_line: usize,
}

/// A single level in an enclosing scope chain (e.g., an `impl` block or method).
#[cfg(any(
    feature = "rust",
    feature = "csharp",
    feature = "typescript",
    feature = "go"
))]
#[derive(Debug, Clone)]
pub(crate) struct ScopeFrame {
    /// Short symbol name for this level (e.g., `"impl MergeSession"` or `"apply_partial"`).
    pub symbol: String,
    /// Compact declaration header for this level (e.g., `"pub fn apply_partial(&mut self) -> ..."`).
    pub header: String,
    /// 1-indexed start line of this declaration.
    pub start_line: usize,
    /// 1-indexed end line of this declaration.
    pub end_line: usize,
}

#[cfg(any(
    feature = "rust",
    feature = "csharp",
    feature = "typescript",
    feature = "go"
))]
impl ScopeFrame {
    /// Builds an [`EnclosingScope`] from a non-empty outermost-to-innermost chain of frames.
    pub(crate) fn into_enclosing_scope(frames: &[Self]) -> Option<EnclosingScope> {
        let innermost = frames.last()?;
        let symbol = frames
            .iter()
            .map(|f| f.symbol.as_str())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" > ");
        let signature = frames
            .iter()
            .map(|f| f.header.as_str())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" > ");

        if symbol.is_empty() && signature.is_empty() {
            return None;
        }

        Some(EnclosingScope {
            symbol,
            signature,
            start_line: innermost.start_line,
            end_line: innermost.end_line,
        })
    }
}

/// Returns `true` if enclosing scope extraction is compiled in for `language`.
#[must_use]
pub fn supports_scope(language: Language) -> bool {
    match language {
        #[cfg(feature = "rust")]
        Language::Rust => true,
        #[cfg(feature = "csharp")]
        Language::CSharp => true,
        #[cfg(feature = "typescript")]
        Language::TypeScript => true,
        #[cfg(feature = "go")]
        Language::Go => true,
        _ => false,
    }
}

/// Finds the enclosing symbol scope for a 1-indexed `line` in clean `source`.
///
/// Returns `None` if `line == 0`, the language is unsupported (or its feature
/// flag is not enabled), the source fails to parse, or `line` is not inside any
/// enclosing declaration (e.g., top-level imports or whitespace).
#[must_use]
pub fn find_enclosing_scope(
    source: &str,
    language: Language,
    line: usize,
) -> Option<EnclosingScope> {
    if line == 0 || !supports_scope(language) {
        return None;
    }

    find_scopes_for_lines(source, language, &[line]).and_then(|mut scopes| scopes.pop().flatten())
}

/// Computes enclosing scope metadata for every hunk in `session` in order.
///
/// Reconstructs a line-preserving clean view of the left side of `session` so
/// 1-indexed line numbers align directly with `hunk.context.start_line_left`
/// and the conflicted file on disk, parses the file once, and queries all hunks.
/// If the left view fails to parse, falls back once to a line-preserving right
/// view queried at `hunk.context.start_line_right`.
///
/// Returns a vector of length `session.hunks().len()`, with `None` entries for
/// top-level hunks, unsupported languages, or unparsable files.
#[must_use]
pub fn resolve_hunk_scopes(
    session: &MergeSession,
    language: Language,
) -> Vec<Option<EnclosingScope>> {
    let hunks = session.hunks();
    if hunks.is_empty() || !supports_scope(language) {
        return vec![None; hunks.len()];
    }

    #[cfg(any(
        feature = "rust",
        feature = "csharp",
        feature = "typescript",
        feature = "go"
    ))]
    {
        let left_source = reconstruct_side_preserving_lines(session, Side::Left);
        let left_lines: Vec<usize> = hunks.iter().map(|h| h.context.start_line_left).collect();
        let mut scopes = find_scopes_for_lines(&left_source, language, &left_lines)
            .unwrap_or_else(|| vec![None; hunks.len()]);

        // Fallback: if left failed to parse or left any hunk without a scope (e.g., a
        // localized syntax error in a tree-sitter language or a right-only declaration),
        // try the right branch view for those unresolved slots.
        if scopes.iter().any(Option::is_none) {
            let right_source = reconstruct_side_preserving_lines(session, Side::Right);
            let right_lines: Vec<usize> =
                hunks.iter().map(|h| h.context.start_line_right).collect();
            if let Some(right_scopes) = find_scopes_for_lines(&right_source, language, &right_lines)
            {
                for (slot, fallback) in scopes.iter_mut().zip(right_scopes) {
                    if slot.is_none() {
                        *slot = fallback;
                    }
                }
            }
        }

        scopes
    }

    #[cfg(not(any(
        feature = "rust",
        feature = "csharp",
        feature = "typescript",
        feature = "go"
    )))]
    {
        vec![None; hunks.len()]
    }
}

/// Parses `source` once for `language` and resolves scopes for every 1-indexed line in `lines`.
///
/// Returns `None` if parsing fails completely (signaling the caller to try a fallback side).
fn find_scopes_for_lines(
    source: &str,
    language: Language,
    lines: &[usize],
) -> Option<Vec<Option<EnclosingScope>>> {
    match language {
        #[cfg(feature = "rust")]
        Language::Rust => rust::find_scopes(source, lines),
        #[cfg(feature = "csharp")]
        Language::CSharp => csharp::find_scopes(source, lines),
        #[cfg(feature = "typescript")]
        Language::TypeScript => typescript::find_scopes(source, lines),
        #[cfg(feature = "go")]
        Language::Go => go::find_scopes(source, lines),
        _ => {
            let _ = (source, lines);
            None
        }
    }
}

/// Which conflict side to project when reconstructing a clean, line-preserving file view.
#[cfg(any(
    feature = "rust",
    feature = "csharp",
    feature = "typescript",
    feature = "go"
))]
#[derive(Debug, Clone, Copy)]
enum Side {
    Left,
    Right,
}

/// Reconstructs a clean file view from `session` using either the left or right side
/// of every conflict hunk while preserving the exact 1-indexed line numbers of the
/// conflicted file on disk via blank-line padding for marker lines and the other side.
#[cfg(any(
    feature = "rust",
    feature = "csharp",
    feature = "typescript",
    feature = "go"
))]
fn reconstruct_side_preserving_lines(session: &MergeSession, side: Side) -> String {
    let mut out_lines: Vec<&str> = Vec::new();
    let mut current_line: usize = 1;
    let hunks = session.hunks();

    for segment in session.segments() {
        match segment {
            Segment::Clean(text) => {
                for line in text.split('\n') {
                    out_lines.push(line);
                    current_line += 1;
                }
            }
            Segment::Conflict(hunk_idx) => {
                let hunk = &hunks[*hunk_idx];
                let (side_text, side_start_line) = match side {
                    Side::Left => (hunk.left.text.as_str(), hunk.context.start_line_left),
                    Side::Right => (hunk.right.text.as_str(), hunk.context.start_line_right),
                };

                let orig_line_count = hunk
                    .original_text
                    .as_deref()
                    .map_or_else(|| line_count_for_text(side_text), line_count_for_text);

                let prefix_blanks = side_start_line
                    .saturating_sub(current_line)
                    .min(orig_line_count);
                out_lines.extend(std::iter::repeat_n("", prefix_blanks));

                let mut emitted = prefix_blanks;
                if !side_text.is_empty() {
                    for line in side_text.split('\n') {
                        out_lines.push(line);
                        emitted += 1;
                    }
                }

                let suffix_blanks = orig_line_count.saturating_sub(emitted);
                out_lines.extend(std::iter::repeat_n("", suffix_blanks));

                current_line += emitted + suffix_blanks;
            }
        }
    }

    out_lines.join("\n")
}

/// Counts the number of lines represented by a `join("\n")` string (always at least 1).
#[cfg(any(
    feature = "rust",
    feature = "csharp",
    feature = "typescript",
    feature = "go"
))]
fn line_count_for_text(text: &str) -> usize {
    text.split('\n').count()
}

/// Collapses multi-line whitespace in a raw declaration header into a clean,
/// compact single-line signature capped at [`MAX_SIGNATURE_LEN`] characters.
#[cfg(any(
    feature = "rust",
    feature = "csharp",
    feature = "typescript",
    feature = "go"
))]
pub(crate) fn normalize_signature(raw: &str) -> String {
    let mut normalized = String::with_capacity(raw.len().min(MAX_SIGNATURE_LEN));
    let mut prev_ws = false;

    for ch in raw.trim().chars() {
        if ch.is_whitespace() {
            if !prev_ws {
                normalized.push(' ');
                prev_ws = true;
            }
        } else {
            normalized.push(ch);
            prev_ws = false;
        }
    }

    // Clean up spacing artifacts produced when collapsing multi-line parameter lists.
    let cleaned = normalized
        .replace(", )", ")")
        .replace("( ", "(")
        .replace(" )", ")")
        .replace(" ,", ",");
    let trimmed = cleaned.trim().trim_end_matches('{').trim_end();

    if trimmed.chars().count() <= MAX_SIGNATURE_LEN {
        trimmed.to_string()
    } else {
        let mut truncated: String = trimmed.chars().take(MAX_SIGNATURE_LEN - 3).collect();
        let trimmed_end = truncated.trim_end().len();
        truncated.truncate(trimmed_end);
        truncated.push_str("...");
        truncated
    }
}

/// Shared tree-sitter utilities for C#, TypeScript, and Go scope extraction.
#[cfg(any(feature = "csharp", feature = "typescript", feature = "go"))]
pub(crate) mod ts_common {
    use tree_sitter::Node;

    /// Returns the 1-indexed `(start_line, end_line)` span of a tree-sitter node.
    pub(crate) fn node_line_span(node: &Node<'_>) -> (usize, usize) {
        let start = node.start_position();
        let end = node.end_position();
        let start_line = start.row + 1;
        let end_line = if end.column == 0 && end.row > start.row {
            end.row
        } else {
            end.row + 1
        };
        (start_line, end_line.max(start_line))
    }

    /// Returns `true` if `node`'s 1-indexed line span contains `target_line`.
    pub(crate) fn node_contains_line(node: &Node<'_>, target_line: usize) -> bool {
        let (start, end) = node_line_span(node);
        target_line >= start && target_line <= end
    }

    /// Extracts the source slice for a tree-sitter node safely.
    pub(crate) fn node_text<'a>(node: &Node<'_>, source: &'a str) -> &'a str {
        source.get(node.start_byte()..node.end_byte()).unwrap_or("")
    }

    /// Slices `source` from `start_byte` up to `body_node.start_byte()` (or `node.end_byte()`
    /// if `body_node` is `None`), normalizing into a compact single-line header.
    pub(crate) fn header_before_body(
        source: &str,
        start_byte: usize,
        node: &Node<'_>,
        body_node: Option<Node<'_>>,
    ) -> String {
        let end_byte = body_node.map_or_else(|| node.end_byte(), |b| b.start_byte());
        source
            .get(start_byte..end_byte)
            .map_or_else(String::new, super::normalize_signature)
    }

    /// Returns `(start_byte, start_line)` of the first child of `node` whose kind does not
    /// match `skip_kind` (e.g., leading `attribute_list` or `decorator` nodes), falling back
    /// to `node`'s own start.
    #[cfg(any(feature = "csharp", feature = "typescript"))]
    pub(crate) fn start_skipping_kind(node: &Node<'_>, skip_kind: &str) -> (usize, usize) {
        for i in 0..node.child_count() {
            if let Some(child) = node.child(i) {
                if child.kind() != skip_kind {
                    return (child.start_byte(), child.start_position().row + 1);
                }
            }
        }
        (node.start_byte(), node.start_position().row + 1)
    }

    /// Returns the first direct child of `node` whose 1-indexed line span contains `target_line`.
    pub(crate) fn find_child_containing_line<'a>(
        node: &Node<'a>,
        target_line: usize,
    ) -> Option<Node<'a>> {
        for i in 0..node.child_count() {
            if let Some(child) = node.child(i) {
                if node_contains_line(&child, target_line) {
                    return Some(child);
                }
            }
        }
        None
    }

    /// Returns the first direct child of `node` whose tree-sitter kind equals `kind`.
    #[cfg(any(feature = "csharp", feature = "go"))]
    pub(crate) fn find_child_kind<'a>(node: &Node<'a>, kind: &str) -> Option<Node<'a>> {
        for i in 0..node.child_count() {
            if let Some(child) = node.child(i) {
                if child.kind() == kind {
                    return Some(child);
                }
            }
        }
        None
    }

    /// Returns `true` if more than half of root-level children are `ERROR` nodes,
    /// indicating the file is fundamentally unparsable as this language.
    pub(crate) fn root_mostly_errors(root: &Node<'_>) -> bool {
        let total = root.child_count();
        if total == 0 {
            return false;
        }
        let errors = (0..total)
            .filter_map(|i| root.child(i))
            .filter(|c| c.is_error() || c.kind() == "ERROR")
            .count();
        u64::try_from(errors).unwrap_or(u64::MAX) * 2 > u64::from(total)
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn unsupported_language_returns_none() {
        let content = "<<<<<<< HEAD\nfoo = 1\n=======\nfoo = 2\n>>>>>>> branch\n";
        let session = MergeSession::from_conflicted(content, PathBuf::from("notes.md")).unwrap();
        let scopes = resolve_hunk_scopes(&session, Language::Markdown);
        assert_eq!(scopes, vec![None]);
        assert!(find_enclosing_scope("# Title\nBody\n", Language::Markdown, 2).is_none());
        assert!(find_enclosing_scope("key = 1\n", Language::Toml, 1).is_none());
        assert!(find_enclosing_scope("def foo():\n    pass\n", Language::Python, 2).is_none());
    }

    #[test]
    fn line_zero_returns_none() {
        assert!(find_enclosing_scope("fn foo() {}\n", Language::Rust, 0).is_none());
    }

    #[test]
    fn empty_session_returns_empty_scopes() {
        let session =
            MergeSession::from_conflicted("fn clean() {}\n", PathBuf::from("a.rs")).unwrap();
        assert!(resolve_hunk_scopes(&session, Language::Rust).is_empty());
    }

    #[cfg(any(
        feature = "rust",
        feature = "csharp",
        feature = "typescript",
        feature = "go"
    ))]
    #[test]
    fn normalize_signature_collapses_multiline_headers() {
        let raw = "pub fn apply_partial(\n    &mut self,\n    opts: &Opts,\n) -> Result<Out, Err>";
        assert_eq!(
            normalize_signature(raw),
            "pub fn apply_partial(&mut self, opts: &Opts) -> Result<Out, Err>"
        );
    }

    #[cfg(any(
        feature = "rust",
        feature = "csharp",
        feature = "typescript",
        feature = "go"
    ))]
    #[test]
    fn line_preserving_reconstruction_keeps_exact_line_numbers() {
        let content = "\
fn first() {
    let a = 1;
<<<<<<< HEAD
    let b = 2;
=======
    let b = 3;
>>>>>>> branch
    a + b
}

fn second() {
<<<<<<< HEAD
    10
=======
    20
>>>>>>> branch
}
";
        let session = MergeSession::from_conflicted(content, PathBuf::from("lib.rs")).unwrap();
        let reconstructed = reconstruct_side_preserving_lines(&session, Side::Left);
        let lines: Vec<&str> = reconstructed.split('\n').collect();

        // Line 1: fn first() {
        assert_eq!(lines[0], "fn first() {");
        // Hunk 0 left starts at line 4 (1-indexed)
        assert_eq!(session.hunks()[0].context.start_line_left, 4);
        assert_eq!(lines[3], "    let b = 2;");
        // Line 9: closing brace of first()
        assert_eq!(lines[8], "}");
        // Line 11: fn second() {
        assert_eq!(lines[10], "fn second() {");
        // Hunk 1 left starts at line 13 (1-indexed)
        assert_eq!(session.hunks()[1].context.start_line_left, 13);
        assert_eq!(lines[12], "    10");
        // Line 17: closing brace of second()
        assert_eq!(lines[16], "}");
    }
}
