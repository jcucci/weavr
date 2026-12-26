//! Parser for `jj status` output.

use std::path::PathBuf;

/// Parses `jj status` output and extracts conflicted file paths.
///
/// Supports both:
/// - Legacy status lines prefixed with `C ` (e.g., `C src/main.rs`)
/// - Modern `jj` conflict summary blocks:
///   ```text
///   Warning: There are unresolved conflicts at these paths:
///   src/main.rs    2-sided conflict
///   ```
#[must_use]
pub fn parse_jj_status(output: &str) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let mut in_conflict_block = false;

    for line in output.lines() {
        let trimmed = line.trim();

        if trimmed.starts_with("Warning: There are unresolved conflicts at these paths:") {
            in_conflict_block = true;
            continue;
        }

        if in_conflict_block {
            if trimmed.is_empty()
                || trimmed.starts_with("Hint:")
                || trimmed.starts_with("Warning:")
                || trimmed.starts_with("Working copy")
                || trimmed.starts_with("Parent commit")
            {
                in_conflict_block = false;
            } else if let Some(path) = parse_conflict_summary_line(trimmed) {
                if !paths.contains(&path) {
                    paths.push(path);
                }
                continue;
            } else {
                in_conflict_block = false;
            }
        }

        let trimmed_start = line.trim_start();
        if let Some(path_str) = trimmed_start.strip_prefix("C ") {
            let path = PathBuf::from(path_str.trim());
            if !paths.contains(&path) {
                paths.push(path);
            }
        }
    }

    paths
}

/// Extracts the file path from a modern `jj status` conflict summary line such as
/// `src/main.rs    2-sided conflict` or `path with spaces/a.rs    2-sided conflict including 1 deletion`.
fn parse_conflict_summary_line(line: &str) -> Option<PathBuf> {
    let sided_idx = line.rfind("-sided conflict")?;
    let before_sided = &line[..sided_idx];
    let digits_start = before_sided
        .rfind(|c: char| !c.is_ascii_digit())
        .map_or(0, |i| i + 1);
    if digits_start == before_sided.len() {
        return None;
    }
    let before_digits = &before_sided[..digits_start];
    if !before_digits.ends_with(char::is_whitespace) {
        return None;
    }
    let path = before_digits.trim_end();
    if path.is_empty() {
        None
    } else {
        Some(PathBuf::from(path))
    }
}

/// Parses `jj status` output and extracts modified (non-conflicted) file paths.
///
/// Returns paths for entries with status prefixes like `M `, `A `, `D `, `R ` —
/// anything that represents a dirty file but is NOT a conflict (`C `).
#[must_use]
pub fn parse_jj_modified(output: &str) -> Vec<PathBuf> {
    output
        .lines()
        .filter_map(|line| {
            let trimmed = line.trim_start();
            // Must be a single-letter status followed by a space
            if trimmed.len() < 3 {
                return None;
            }
            let first = trimmed.as_bytes()[0];
            let second = trimmed.as_bytes()[1];
            // Skip conflicts (handled separately) and non-status lines
            if second != b' ' || first == b'C' {
                return None;
            }
            // Accept known status letters: M(odified), A(dded), D(eleted), R(enamed)
            if matches!(first, b'M' | b'A' | b'D' | b'R') {
                Some(PathBuf::from(trimmed[2..].trim()))
            } else {
                None
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_empty_output() {
        let result = parse_jj_status("");
        assert!(result.is_empty());
    }

    #[test]
    fn parse_no_conflicts() {
        let output = "Working copy changes:\nM src/lib.rs\nA new_file.rs\n";
        let result = parse_jj_status(output);
        assert!(result.is_empty());
    }

    #[test]
    fn parse_single_conflict() {
        let output = "Working copy changes:\nC src/main.rs\nM src/lib.rs\n";
        let result = parse_jj_status(output);
        assert_eq!(result, vec![PathBuf::from("src/main.rs")]);
    }

    #[test]
    fn parse_multiple_conflicts() {
        let output = "Working copy changes:\nC src/main.rs\nC src/lib.rs\nC tests/test.rs\n";
        let result = parse_jj_status(output);
        assert_eq!(
            result,
            vec![
                PathBuf::from("src/main.rs"),
                PathBuf::from("src/lib.rs"),
                PathBuf::from("tests/test.rs"),
            ]
        );
    }

    #[test]
    fn parse_mixed_status_lines() {
        let output = "\
Working copy changes:
M modified.rs
C conflicted.rs
A added.rs
D deleted.rs
C another_conflict.rs
";
        let result = parse_jj_status(output);
        assert_eq!(
            result,
            vec![
                PathBuf::from("conflicted.rs"),
                PathBuf::from("another_conflict.rs"),
            ]
        );
    }

    #[test]
    fn parse_with_leading_whitespace() {
        let output = "  C src/main.rs\n";
        let result = parse_jj_status(output);
        assert_eq!(result, vec![PathBuf::from("src/main.rs")]);
    }

    #[test]
    fn parse_nested_path() {
        let output = "C deep/nested/path/file.rs\n";
        let result = parse_jj_status(output);
        assert_eq!(result, vec![PathBuf::from("deep/nested/path/file.rs")]);
    }

    #[test]
    fn ignores_lines_without_c_prefix() {
        let output = "The working copy is clean\nNothing to see here\n";
        let result = parse_jj_status(output);
        assert!(result.is_empty());
    }

    #[test]
    fn parse_path_with_spaces() {
        let output = "C path with spaces/file.rs\n";
        let result = parse_jj_status(output);
        assert_eq!(result, vec![PathBuf::from("path with spaces/file.rs")]);
    }

    #[test]
    fn modified_empty_output() {
        let result = parse_jj_modified("");
        assert!(result.is_empty());
    }

    #[test]
    fn modified_picks_up_modified_files() {
        let output = "Working copy changes:\nM src/lib.rs\nA new_file.rs\n";
        let result = parse_jj_modified(output);
        assert_eq!(
            result,
            vec![PathBuf::from("src/lib.rs"), PathBuf::from("new_file.rs")]
        );
    }

    #[test]
    fn modified_skips_conflicts() {
        let output = "C conflict.rs\nM modified.rs\n";
        let result = parse_jj_modified(output);
        assert_eq!(result, vec![PathBuf::from("modified.rs")]);
    }

    #[test]
    fn modified_skips_non_status_lines() {
        let output = "Working copy changes:\nM src/lib.rs\nThe working copy is clean\n";
        let result = parse_jj_modified(output);
        assert_eq!(result, vec![PathBuf::from("src/lib.rs")]);
    }

    #[test]
    fn modified_picks_up_deleted() {
        let output = "D removed.rs\n";
        let result = parse_jj_modified(output);
        assert_eq!(result, vec![PathBuf::from("removed.rs")]);
    }

    #[test]
    fn modified_picks_up_renamed() {
        let output = "R old_name.rs\n";
        let result = parse_jj_modified(output);
        assert_eq!(result, vec![PathBuf::from("old_name.rs")]);
    }

    #[test]
    fn parse_modern_jj_conflict_warning_block() {
        let output = "\
The working copy has no changes.
Working copy  (@) : vmswtpvt ec135491 (conflict) (empty) merge
Parent commit (@-): rkoutrlw b6f899d2 left | left
Parent commit (@-): wwoqqklq 05790501 right | right
Warning: There are unresolved conflicts at these paths:
src/codec.rs    2-sided conflict
src/path with spaces/policy.rs    2-sided conflict including 1 deletion
";
        let result = parse_jj_status(output);
        assert_eq!(
            result,
            vec![
                PathBuf::from("src/codec.rs"),
                PathBuf::from("src/path with spaces/policy.rs"),
            ]
        );
    }

    #[test]
    fn conflict_summary_requires_whitespace_before_side_count() {
        let output = "\
Warning: There are unresolved conflicts at these paths:
bogus2-sided conflict
";
        assert!(parse_jj_status(output).is_empty());
    }
}
