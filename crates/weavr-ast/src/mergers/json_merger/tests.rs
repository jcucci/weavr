//! Unit tests for `JsonMerger`.

use std::path::Path;

use weavr_core::{ConflictHunk, HunkContent, HunkContext, HunkId, HunkState, Language};

use crate::mergers::test_utils::make_hunk;
use crate::{AstMergeResult, AstMerger};

use super::JsonMerger;

fn merge(left: &str, right: &str) -> Option<AstMergeResult> {
    let merger = JsonMerger::new();
    merger.try_merge(&make_hunk(left, right, None)).unwrap()
}

fn merge_three_way(base: &str, left: &str, right: &str) -> Option<AstMergeResult> {
    let merger = JsonMerger::new();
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
fn supports_json_and_excludes_lockfiles() {
    let merger = JsonMerger::new();
    assert_eq!(merger.supported_languages(), &[Language::Json]);
    assert!(merger.supports(Path::new("package.json"), Language::Json));
    assert!(merger.supports(Path::new("tsconfig.json"), Language::Json));
    assert!(!merger.supports(Path::new("package-lock.json"), Language::Json));
    assert!(!merger.supports(Path::new("nested/package-lock.json"), Language::Json));
    assert!(!merger.supports(Path::new("npm-shrinkwrap.json"), Language::Json));
    assert!(!merger.supports(Path::new("Cargo.toml"), Language::Toml));
}

#[test]
fn full_json_object_nested_merge() {
    let left = r#"{
  "name": "my-app",
  "dependencies": {
    "lodash": "^4.17.21",
    "axios": "^1.6.0"
  }
}"#;
    let right = r#"{
  "name": "my-app",
  "dependencies": {
    "lodash": "^4.17.21",
    "zod": "^3.22.0"
  }
}"#;
    let res = merge(left, right).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&res.content).expect("valid JSON");
    assert_eq!(parsed["name"], "my-app");
    assert_eq!(parsed["dependencies"]["lodash"], "^4.17.21");
    assert_eq!(parsed["dependencies"]["axios"], "^1.6.0");
    assert_eq!(parsed["dependencies"]["zod"], "^3.22.0");
}

#[test]
fn package_json_member_fragment_no_trailing_comma() {
    let left = "    \"axios\": \"^1.6.0\"";
    let right = "    \"zod\": \"^3.22.0\"";
    let res = merge(left, right).unwrap();

    // Left must gain a comma; right must NOT have a trailing comma (end of object)
    assert_eq!(
        res.content,
        "    \"axios\": \"^1.6.0\",\n    \"zod\": \"^3.22.0\""
    );
    let wrapped = format!("{{\n{}\n}}", res.content);
    let parsed: serde_json::Value = serde_json::from_str(&wrapped).expect("valid JSON");
    assert_eq!(parsed["axios"], "^1.6.0");
    assert_eq!(parsed["zod"], "^3.22.0");
}

#[test]
fn package_json_member_fragment_with_trailing_commas() {
    let left = "    \"axios\": \"^1.6.0\",";
    let right = "    \"zod\": \"^3.22.0\",";
    let res = merge(left, right).unwrap();

    // Both had trailing commas (more keys follow), so output preserves trailing comma
    assert_eq!(
        res.content,
        "    \"axios\": \"^1.6.0\",\n    \"zod\": \"^3.22.0\","
    );
}

#[test]
fn package_json_classic_shared_last_entry_comma_conflict() {
    let base = "    \"lodash\": \"^4.17.21\"";
    let left = "    \"lodash\": \"^4.17.21\",\n    \"axios\": \"^1.6.0\"";
    let right = "    \"lodash\": \"^4.17.21\",\n    \"zod\": \"^3.22.0\"";
    let res = merge_three_way(base, left, right).unwrap();

    // Verify valid JSON when placed at end of enclosing object
    let wrapped = format!("{{\n  \"dependencies\": {{\n{}\n  }}\n}}", res.content);
    let parsed: serde_json::Value = serde_json::from_str(&wrapped).expect("valid JSON");
    assert_eq!(parsed["dependencies"]["lodash"], "^4.17.21");
    assert_eq!(parsed["dependencies"]["axios"], "^1.6.0");
    assert_eq!(parsed["dependencies"]["zod"], "^3.22.0");
    assert!(
        !res.content.trim_end().ends_with(','),
        "must not emit trailing comma at end of object"
    );
}

#[test]
fn mixed_trailing_comma_resolved_from_after_context() {
    let left = "    \"axios\": \"^1.6.0\",";
    let right = "    \"zod\": \"^3.22.0\"";
    let hunk = make_hunk_with_context(left, right, None, &["  \"dependencies\": {"], &["  }"]);

    let res = JsonMerger::new().try_merge(&hunk).unwrap().unwrap();
    assert!(!res.content.trim_end().ends_with(','));

    let hunk_mid = make_hunk_with_context(
        left,
        right,
        None,
        &["  \"dependencies\": {"],
        &["    \"lodash\": \"^4.17.21\""],
    );
    let res_mid = JsonMerger::new().try_merge(&hunk_mid).unwrap().unwrap();
    assert!(res_mid.content.trim_end().ends_with(','));
}

#[test]
fn mixed_trailing_comma_without_context_bails_out() {
    let left = "    \"axios\": \"^1.6.0\",";
    let right = "    \"zod\": \"^3.22.0\"";
    assert!(merge(left, right).is_none());
}

#[test]
fn three_way_respects_deletion_and_single_side_edit() {
    let base = r#"{"a": 1, "b": 2, "c": 3}"#;
    let left = r#"{"a": 10, "c": 3}"#; // modified a, deleted b
    let right = r#"{"a": 1, "b": 2, "c": 3, "d": 4}"#; // added d
    let res = merge_three_way(base, left, right).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&res.content).expect("valid JSON");
    assert_eq!(parsed["a"], 10);
    assert!(parsed.get("b").is_none());
    assert_eq!(parsed["c"], 3);
    assert_eq!(parsed["d"], 4);
}

#[test]
fn conflicting_scalar_values_bail_out() {
    let left = r#"{"version": "1.0.0"}"#;
    let right = r#"{"version": "2.0.0"}"#;
    assert!(merge(left, right).is_none());
}

#[test]
fn conflicting_arrays_bail_out() {
    let left = r#"{"files": ["dist", "src"]}"#;
    let right = r#"{"files": ["dist", "lib"]}"#;
    assert!(merge(left, right).is_none());
}

#[test]
fn duplicate_key_in_single_side_bails_out() {
    let left = r#"{"a": 1, "a": 2}"#;
    let right = r#"{"b": 3}"#;
    assert!(merge(left, right).is_none());
}

#[test]
fn unparsable_json_bails_out() {
    assert!(merge("{ broken", r#"{"a": 1}"#).is_none());
}

#[test]
fn multi_sided_hunk_bails_out() {
    let mut hunk = make_hunk(r#"{"a": 1}"#, r#"{"b": 2}"#, None);
    hunk.extra_sides.push(HunkContent {
        text: r#"{"c": 3}"#.to_string(),
    });
    assert!(JsonMerger::new().try_merge(&hunk).unwrap().is_none());
}

#[test]
fn deterministic_output() {
    let left = r#"{"b": 2, "a": 1}"#;
    let right = r#"{"a": 1, "c": 3}"#;
    let r1 = merge(left, right).unwrap();
    let r2 = merge(left, right).unwrap();
    assert_eq!(r1.content, r2.content);
    assert!((r1.confidence - r2.confidence).abs() < f32::EPSILON);
}

#[test]
fn three_way_deleting_last_object_member_bails_out_to_avoid_dangling_comma() {
    // If the sole entry at the end of a JSON object is deleted, returning `""`
    // would leave a dangling trailing comma on `"express": "^4.18.0",` above.
    let hunk = make_hunk_with_context(
        "",
        "    \"axios\": \"^1.6.0\"",
        Some("    \"axios\": \"^1.6.0\""),
        &["  \"dependencies\": {", "    \"express\": \"^4.18.0\","],
        &["  }"],
    );
    assert!(JsonMerger::new().try_merge(&hunk).unwrap().is_none());
}
