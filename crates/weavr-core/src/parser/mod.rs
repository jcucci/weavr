//! Conflict marker parsing.
//!
//! All types in this module are **stable** and covered by semantic versioning.

mod git;
mod jj_diff;
mod jj_snapshot;

use serde::{Deserialize, Serialize};

use crate::{ConflictFormat, ConflictHunk, ParseError};

/// Default number of context lines before and after a conflict.
pub const DEFAULT_CONTEXT_LINES: usize = 3;

/// A segment of a file - either clean text or a conflict.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Segment {
    /// Non-conflicting text (preserved exactly).
    Clean(String),
    /// A conflict hunk (index into `ParsedConflict::hunks`).
    Conflict(usize),
}

/// Result of parsing a conflicted file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ParsedConflict {
    /// All conflict hunks in file order.
    pub hunks: Vec<ConflictHunk>,
    /// File structure with clean text and conflict references.
    pub segments: Vec<Segment>,
    /// The conflict marker format detected in the file.
    #[serde(default)]
    pub format: Option<ConflictFormat>,
    /// Whether the original input ended with a trailing newline (`\n`).
    #[serde(default)]
    pub trailing_newline: bool,
}

/// Parses conflict markers from file content.
///
/// Auto-detects the conflict format (Git, jj snapshot, or jj diff) and
/// dispatches to the appropriate parser. Supports standard 2-way, diff3
/// 3-way (Git), jj snapshot format, and jj diff format conflicts.
///
/// # Arguments
///
/// * `content` - The file content containing conflict markers.
///
/// # Errors
///
/// Returns `ParseError::InvalidMarkers` for:
/// - Nested conflict markers
/// - Mismatched or orphaned markers
/// - Unclosed conflicts at EOF
///
/// Returns `ParseError::MalformedContent` for:
/// - Multi-sided jj conflicts (3+ sides)
/// - Mismatched bases in pure diff format
///
/// # Examples
///
/// ```
/// use weavr_core::parse_conflict_markers;
///
/// let content = r#"before
/// <<<<<<< HEAD
/// left content
/// =======
/// right content
/// >>>>>>> branch
/// after"#;
///
/// let parsed = parse_conflict_markers(content).unwrap();
/// assert_eq!(parsed.hunks.len(), 1);
/// ```
pub fn parse_conflict_markers(content: &str) -> Result<ParsedConflict, ParseError> {
    parse_conflict_markers_with_context(content, DEFAULT_CONTEXT_LINES)
}

/// Parses conflict markers from file content with a configurable number of context lines.
///
/// Behaves identically to [`parse_conflict_markers`], except each hunk captures up to
/// `context_lines` lines before and after the conflict markers instead of
/// [`DEFAULT_CONTEXT_LINES`].
///
/// # Errors
///
/// Returns `ParseError::InvalidMarkers` or `ParseError::MalformedContent` under
/// the same conditions as [`parse_conflict_markers`].
pub fn parse_conflict_markers_with_context(
    content: &str,
    context_lines: usize,
) -> Result<ParsedConflict, ParseError> {
    match crate::detect_format(content) {
        Some(ConflictFormat::JjSnapshot) => {
            jj_snapshot::parse_jj_snapshot_markers(content, context_lines)
        }
        Some(ConflictFormat::JjDiff) => jj_diff::parse_jj_diff_markers(content, context_lines),
        Some(ConflictFormat::Git) | None => git::parse_git_markers(content, context_lines),
    }
}

/// Fills in the 'after' context for all hunks using explicit 1-indexed
/// `<<<<<<<` (`start_lines`) and `>>>>>>>` (`end_lines`) marker positions.
fn fill_after_context(
    hunks: &mut [ConflictHunk],
    lines: &[&str],
    start_lines: &[usize],
    end_lines: &[usize],
    context_lines: usize,
) {
    let hunk_count = hunks.len();

    for hunk_index in 0..hunk_count {
        // 1-indexed line of >>>>>>> equals 0-indexed line immediately after >>>>>>>
        let after_start = end_lines[hunk_index];
        let after_end = after_start.saturating_add(context_lines).min(lines.len());

        // Stop before the next conflict's <<<<<<< marker (convert 1-indexed to 0-indexed)
        let next_conflict_start = if hunk_index + 1 < hunk_count {
            start_lines[hunk_index + 1].saturating_sub(1)
        } else {
            usize::MAX
        };

        let actual_end = after_end.min(next_conflict_start);

        if after_start < actual_end && after_start < lines.len() {
            hunks[hunk_index].context.after = lines[after_start..actual_end]
                .iter()
                .map(|s| (*s).to_string())
                .collect();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configurable_context_lines_git() {
        let content = "\
line 1
line 2
line 3
line 4
line 5
<<<<<<< HEAD
left
=======
right
>>>>>>> branch
line 6
line 7
line 8
line 9
line 10";

        let zero = parse_conflict_markers_with_context(content, 0).unwrap();
        assert!(zero.hunks[0].context.before.is_empty());
        assert!(zero.hunks[0].context.after.is_empty());

        let five = parse_conflict_markers_with_context(content, 5).unwrap();
        assert_eq!(
            five.hunks[0].context.before,
            vec!["line 1", "line 2", "line 3", "line 4", "line 5"]
        );
        assert_eq!(
            five.hunks[0].context.after,
            vec!["line 6", "line 7", "line 8", "line 9", "line 10"]
        );
    }

    #[test]
    fn large_context_lines_does_not_bleed_across_adjacent_conflicts() {
        let content = "\
top
<<<<<<< HEAD
a1
=======
b1
>>>>>>> branch
between
<<<<<<< HEAD
a2
=======
b2
>>>>>>> branch
bottom";

        let parsed = parse_conflict_markers_with_context(content, 50).unwrap();
        assert_eq!(parsed.hunks[0].context.before, vec!["top"]);
        assert_eq!(parsed.hunks[0].context.after, vec!["between"]);
        assert_eq!(parsed.hunks[1].context.before, vec!["between"]);
        assert_eq!(parsed.hunks[1].context.after, vec!["bottom"]);
    }

    #[test]
    fn configurable_context_lines_jj_snapshot_and_diff() {
        let snapshot = "\
l1
l2
l3
l4
<<<<<<< Conflict 1 of 1
+++++++ Side #1
left
------- Base
base
+++++++ Side #2
right
>>>>>>> Conflict 1 of 1
l5
l6
l7
l8";
        let parsed = parse_conflict_markers_with_context(snapshot, 4).unwrap();
        assert_eq!(parsed.hunks[0].context.before, vec!["l1", "l2", "l3", "l4"]);
        assert_eq!(parsed.hunks[0].context.after, vec!["l5", "l6", "l7", "l8"]);

        let diff = "\
l1
l2
l3
l4
<<<<<<< Conflict 1 of 1
+++++++ Side #1
left
%%%%%%% Side #2
 ctx
-base
+right
>>>>>>> Conflict 1 of 1
l5
l6
l7
l8";
        let parsed = parse_conflict_markers_with_context(diff, 4).unwrap();
        assert_eq!(parsed.hunks[0].context.before, vec!["l1", "l2", "l3", "l4"]);
        assert_eq!(parsed.hunks[0].context.after, vec!["l5", "l6", "l7", "l8"]);
    }
}
