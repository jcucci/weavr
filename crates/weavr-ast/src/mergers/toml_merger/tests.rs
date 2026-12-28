//! Unit tests for `TomlMerger`.

use std::path::Path;

use weavr_core::{ConflictHunk, HunkContent, HunkContext, HunkId, HunkState, Language};

use crate::mergers::test_utils::make_hunk;
use crate::{AstMergeResult, AstMerger};

use super::TomlMerger;

fn merge(left: &str, right: &str) -> Option<AstMergeResult> {
    let merger = TomlMerger::new();
    merger.try_merge(&make_hunk(left, right, None)).unwrap()
}

fn merge_three_way(base: &str, left: &str, right: &str) -> Option<AstMergeResult> {
    let merger = TomlMerger::new();
    merger
        .try_merge(&make_hunk(left, right, Some(base)))
        .unwrap()
}

fn make_hunk_with_context(
    left: &str,
    right: &str,
    base: Option<&str>,
    before: &[&str],
    after: &[&str],
) -> ConflictHunk {
    ConflictHunk::new(
        HunkId(1),
        HunkContent {
            text: left.to_string(),
        },
        HunkContent {
            text: right.to_string(),
        },
        base.map(|b| HunkContent {
            text: b.to_string(),
        }),
        HunkContext {
            before: before.iter().map(|s| (*s).to_string()).collect(),
            after: after.iter().map(|s| (*s).to_string()).collect(),
            start_line_left: 1,
            start_line_right: 1,
        },
        HunkState::default(),
    )
}

#[test]
fn supports_toml_only() {
    let merger = TomlMerger::new();
    assert_eq!(merger.supported_languages(), &[Language::Toml]);
    assert!(merger.supports(Path::new("Cargo.toml"), Language::Toml));
    assert!(merger.supports(Path::new(".weavr.toml"), Language::Toml));
    assert!(!merger.supports(Path::new("package.json"), Language::Json));
    assert!(!merger.supports(Path::new("Cargo.lock"), Language::Unknown));
}

#[test]
fn bare_dependencies_disjoint_preserves_verbatim_inline_tables_and_comments() {
    let left = "# HTTP client\nreqwest = { version = \"0.13\", default-features = false }";
    let right = "thiserror = \"2.0\"";
    let hunk = make_hunk_with_context(
        left,
        right,
        None,
        &["[dependencies]", "serde = \"1.0\""],
        &[],
    );

    let res = TomlMerger::new().try_merge(&hunk).unwrap().unwrap();
    assert_eq!(res.content, format!("{left}\n{right}"));
    // Must not introduce stray `[reqwest]` section headers
    assert!(!res.content.contains("[reqwest]"));
    assert!(res.confidence >= 0.85);
}

#[test]
fn bare_dependencies_overlapping_keeps_inline_table_format() {
    let left = "serde = \"1.0\"\ntokio = { version = \"1\", features = [\"rt\"] }";
    let right = "serde = \"1.0\"\nclap = { version = \"4\", features = [\"derive\"] }";
    let res = merge(left, right).unwrap();

    // Must remain valid under an enclosing `[dependencies]` table without emitting `[tokio]`
    let full_doc = format!("[dependencies]\n{}\n", res.content);
    let parsed: toml::Table = toml::from_str(&full_doc).expect("valid Cargo.toml");
    let deps = parsed["dependencies"].as_table().unwrap();
    assert!(deps.contains_key("serde"));
    assert!(deps.contains_key("tokio"));
    assert!(deps.contains_key("clap"));
    assert!(!res.content.contains("[tokio]"));
    assert!(!res.content.contains("[clap]"));
}

#[test]
fn nested_inline_table_disjoint_keys_merge() {
    let left = "serde = { version = \"1.0\", optional = true }";
    let right = "serde = { version = \"1.0\", default-features = false }";
    let res = merge(left, right).unwrap();

    let full_doc = format!("[dependencies]\n{}\n", res.content);
    let parsed: toml::Table = toml::from_str(&full_doc).expect("valid TOML");
    let serde_dep = parsed["dependencies"]["serde"].as_table().unwrap();
    assert_eq!(serde_dep["version"].as_str(), Some("1.0"));
    assert_eq!(serde_dep["optional"].as_bool(), Some(true));
    assert_eq!(serde_dep["default-features"].as_bool(), Some(false));
}

#[test]
fn full_table_sections_merge_recursively() {
    let left = "\
[dependencies]
serde = \"1.0\"
tokio = \"1.0\"";
    let right = "\
[dependencies]
serde = \"1.0\"
thiserror = \"2.0\"";
    let res = merge(left, right).unwrap();
    let parsed: toml::Table = toml::from_str(&res.content).expect("valid TOML");
    let deps = parsed["dependencies"].as_table().unwrap();
    assert_eq!(deps.len(), 3);
    assert!(deps.contains_key("serde"));
    assert!(deps.contains_key("tokio"));
    assert!(deps.contains_key("thiserror"));
}

#[test]
fn disjoint_top_level_sections_preserve_verbatim() {
    let left = "[dev-dependencies]\ntempfile = \"3\"";
    let right = "[features]\ndefault = []";
    let res = merge(left, right).unwrap();
    assert_eq!(res.content, format!("{left}\n\n{right}"));
}

#[test]
fn three_way_respects_deletion_and_one_sided_edit() {
    let base = "a = \"1\"\nb = \"2\"\nc = \"3\"";
    let left = "a = \"1-updated\"\nc = \"3\""; // updated a, deleted b
    let right = "a = \"1\"\nb = \"2\"\nc = \"3\"\nd = \"4\""; // added d
    let res = merge_three_way(base, left, right).unwrap();
    let parsed: toml::Table = toml::from_str(&res.content).expect("valid TOML");
    assert_eq!(parsed["a"].as_str(), Some("1-updated"));
    assert!(!parsed.contains_key("b"));
    assert_eq!(parsed["c"].as_str(), Some("3"));
    assert_eq!(parsed["d"].as_str(), Some("4"));
    assert!(res.confidence >= 0.90);
}

#[test]
fn conflicting_scalar_values_bail_out() {
    let left = "version = \"0.2.0\"";
    let right = "version = \"0.3.0\"";
    assert!(merge(left, right).is_none());
}

#[test]
fn conflicting_arrays_bail_out() {
    let left = "features = [\"a\", \"b\"]";
    let right = "features = [\"a\", \"c\"]";
    assert!(merge(left, right).is_none());
}

#[test]
fn modify_vs_delete_three_way_bails_out() {
    let base = "timeout = 10";
    let left = "timeout = 30";
    let right = "";
    assert!(merge_three_way(base, left, right).is_none());
}

#[test]
fn mixed_section_header_and_bare_key_mid_file_bails_out() {
    let left = "[dev-dependencies]\ntempfile = \"3\"";
    let right = "thiserror = \"2.0\"";
    let hunk = make_hunk_with_context(
        left,
        right,
        None,
        &["[dependencies]", "serde = \"1.0\""],
        &[],
    );
    assert!(TomlMerger::new().try_merge(&hunk).unwrap().is_none());
}

#[test]
fn duplicate_key_in_single_side_bails_out() {
    let left = "a = 1\na = 2";
    let right = "b = 3";
    assert!(merge(left, right).is_none());
}

#[test]
fn unparsable_toml_bails_out() {
    assert!(merge("not valid = = toml", "a = 1").is_none());
}

#[test]
fn multi_sided_hunk_bails_out() {
    let mut hunk = make_hunk("a = 1", "b = 2", None);
    hunk.extra_sides.push(HunkContent {
        text: "c = 3".to_string(),
    });
    assert!(TomlMerger::new().try_merge(&hunk).unwrap().is_none());
}

#[test]
fn deterministic_output() {
    let left = "b = 2\na = 1";
    let right = "a = 1\nc = 3";
    let r1 = merge(left, right).unwrap();
    let r2 = merge(left, right).unwrap();
    assert_eq!(r1.content, r2.content);
    assert!((r1.confidence - r2.confidence).abs() < f32::EPSILON);
}

#[test]
fn section_headers_before_trailing_bare_keys_bail_out_to_avoid_reparenting() {
    // `anyhow = "1.0"` after the hunk belongs to `[dependencies]`.
    // Emitting `[dependencies.clap]` or `[dev-dependencies]` before it would
    // silently re-parent `anyhow` into the wrong table, so we must bail out.
    let left = "[dependencies]\nserde = \"1.0\"\ntokio = \"1.0\"";
    let right = "[dependencies]\nserde = \"1.0\"\nclap = { version = \"4\" }";
    let hunk = make_hunk_with_context(
        left,
        right,
        None,
        &["[package]", "name = \"demo\""],
        &["anyhow = \"1.0\""],
    );
    assert!(TomlMerger::new().try_merge(&hunk).unwrap().is_none());
}
