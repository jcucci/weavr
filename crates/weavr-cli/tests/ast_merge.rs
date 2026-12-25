//! Integration tests for AST merging across merge-driver, headless, and resolve modes.

use std::io::Write;

use assert_cmd::Command;
#[cfg(feature = "ast-rust")]
use serde_json::Value;
use tempfile::NamedTempFile;

fn weavr_cmd() -> Command {
    Command::cargo_bin("weavr").unwrap()
}

fn temp_file(content: &str) -> NamedTempFile {
    let mut f = NamedTempFile::new().unwrap();
    f.write_all(content.as_bytes()).unwrap();
    f.flush().unwrap();
    f
}

// =========================================================================
// Merge-driver AST tests
// =========================================================================

#[cfg(feature = "ast-rust")]
#[test]
fn merge_driver_ast_full_merge_exits_0() {
    let base = temp_file("use std::collections::HashMap;\n\nfn main() {}\n");
    let ours = temp_file("use std::collections::HashMap;\nuse std::io;\n\nfn main() {}\n");
    let theirs =
        temp_file("use std::collections::HashMap;\nuse std::path::PathBuf;\n\nfn main() {}\n");

    let output = weavr_cmd()
        .args([
            "merge-driver",
            "--strategy=ast",
            "--format=json",
            base.path().to_str().unwrap(),
            ours.path().to_str().unwrap(),
            theirs.path().to_str().unwrap(),
            "7",
            "src/lib.rs",
        ])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty());

    let result = std::fs::read_to_string(ours.path()).unwrap();
    assert!(result.contains("std::collections::HashMap"));
    assert!(result.contains("std::io"));
    assert!(result.contains("std::path::PathBuf"));
    assert!(!result.contains("<<<<<<<"));

    let json: Value = serde_json::from_slice(&output.stderr).expect("valid JSON on stderr");
    assert_eq!(json["clean_merge"], false);
    assert_eq!(json["hunks_resolved"], 1);
    assert_eq!(json["unresolved_hunks"], serde_json::json!([]));
    assert_eq!(json["strategy"], "ast");
    assert_eq!(json["hunks"][0]["strategy"], "ast_merged");
}

#[cfg(feature = "ast-rust")]
#[test]
fn merge_driver_ast_partial_merge_preserves_ambiguous_markers_and_exits_1() {
    let base = temp_file(
        "\
use std::collections::HashMap;

fn keep() {}

fn greet() -> &'static str {
    \"base\"
}
",
    );
    let ours = temp_file(
        "\
use std::collections::HashMap;
use std::io;

fn keep() {}

fn greet() -> &'static str {
    \"ours\"
}
",
    );
    let theirs = temp_file(
        "\
use std::collections::HashMap;
use std::path::PathBuf;

fn keep() {}

fn greet() -> &'static str {
    \"theirs\"
}
",
    );

    let output = weavr_cmd()
        .args([
            "merge-driver",
            "--strategy=ast",
            "--format=json",
            base.path().to_str().unwrap(),
            ours.path().to_str().unwrap(),
            theirs.path().to_str().unwrap(),
            "7",
            "src/lib.rs",
        ])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());

    let result = std::fs::read_to_string(ours.path()).unwrap();
    // First hunk (imports) was structurally merged
    assert!(result.contains("std::io"));
    assert!(result.contains("std::path::PathBuf"));
    // Second hunk (conflicting function body) retains conflict markers
    assert!(result.contains("<<<<<<<"));
    assert!(result.contains("\"ours\""));
    assert!(result.contains("\"theirs\""));

    let json: Value = serde_json::from_slice(&output.stderr).expect("valid JSON on stderr");
    assert_eq!(json["hunks_resolved"], 1);
    assert_eq!(json["unresolved_hunks"], serde_json::json!([1]));
    assert_eq!(json["strategy"], "ast");
    assert_eq!(json["hunks"][0]["strategy"], "ast_merged");
    assert_eq!(json["hunks"][1]["strategy"], "unresolved");
}

#[cfg(feature = "ast-rust")]
#[test]
fn merge_driver_ast_partial_with_fallback_strategy_resolves_all_and_exits_0() {
    let base = temp_file(
        "\
use std::collections::HashMap;

fn keep() {}

fn greet() -> &'static str {
    \"base\"
}
",
    );
    let ours = temp_file(
        "\
use std::collections::HashMap;
use std::io;

fn keep() {}

fn greet() -> &'static str {
    \"ours\"
}
",
    );
    let theirs = temp_file(
        "\
use std::collections::HashMap;
use std::path::PathBuf;

fn keep() {}

fn greet() -> &'static str {
    \"theirs\"
}
",
    );

    let output = weavr_cmd()
        .args([
            "merge-driver",
            "--strategy=ast",
            "--fallback-strategy=right",
            "--format=json",
            base.path().to_str().unwrap(),
            ours.path().to_str().unwrap(),
            theirs.path().to_str().unwrap(),
            "7",
            "src/lib.rs",
        ])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0));

    let result = std::fs::read_to_string(ours.path()).unwrap();
    assert!(result.contains("std::io"));
    assert!(result.contains("std::path::PathBuf"));
    assert!(result.contains("\"theirs\""));
    assert!(!result.contains("\"ours\""));
    assert!(!result.contains("<<<<<<<"));

    let json: Value = serde_json::from_slice(&output.stderr).expect("valid JSON on stderr");
    assert_eq!(json["hunks_resolved"], 2);
    assert_eq!(json["unresolved_hunks"], serde_json::json!([]));
    assert_eq!(json["hunks"][0]["strategy"], "ast_merged");
    assert_eq!(json["hunks"][1]["strategy"], "right");
}

#[test]
fn merge_driver_ast_unsupported_language_preserves_markers_without_fallback() {
    let base = temp_file("line1\ncommon\nline3\n");
    let ours = temp_file("line1\nours-change\nline3\n");
    let theirs = temp_file("line1\ntheirs-change\nline3\n");

    let output = weavr_cmd()
        .args([
            "merge-driver",
            "--strategy=ast",
            base.path().to_str().unwrap(),
            ours.path().to_str().unwrap(),
            theirs.path().to_str().unwrap(),
            "7",
            "notes.txt",
        ])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    let result = std::fs::read_to_string(ours.path()).unwrap();
    assert!(result.contains("<<<<<<<"));
    assert!(result.contains("ours-change"));
    assert!(result.contains("theirs-change"));
}

#[test]
fn merge_driver_ast_unsupported_language_honors_fallback_strategy() {
    let base = temp_file("line1\ncommon\nline3\n");
    let ours = temp_file("line1\nours-change\nline3\n");
    let theirs = temp_file("line1\ntheirs-change\nline3\n");

    let output = weavr_cmd()
        .args([
            "merge-driver",
            "--strategy=ast",
            "--fallback-strategy=right",
            base.path().to_str().unwrap(),
            ours.path().to_str().unwrap(),
            theirs.path().to_str().unwrap(),
            "7",
            "notes.txt",
        ])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0));
    let result = std::fs::read_to_string(ours.path()).unwrap();
    assert!(result.contains("theirs-change"));
    assert!(!result.contains("ours-change"));
    assert!(!result.contains("<<<<<<<"));
}

// =========================================================================
// Headless AST tests
// =========================================================================

#[cfg(feature = "ast-rust")]
#[test]
fn headless_ast_full_merge_with_partial_exits_0() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("lib.rs");
    std::fs::write(
        &file,
        "\
<<<<<<< HEAD
use std::collections::HashMap;
use std::io;
=======
use std::collections::HashMap;
use std::path::PathBuf;
>>>>>>> branch
",
    )
    .unwrap();

    let output = weavr_cmd()
        .args([
            "--headless",
            "--strategy=ast",
            "--partial",
            "--format=json",
            file.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0));
    let json: Value = serde_json::from_slice(&output.stdout).expect("valid JSON");
    assert_eq!(json["results"][0]["hunks_resolved"], 1);
    assert_eq!(
        json["results"][0]["unresolved_hunks"],
        serde_json::json!([])
    );
    assert_eq!(json["results"][0]["hunks"][0]["strategy"], "ast_merged");

    let result = std::fs::read_to_string(&file).unwrap();
    assert!(result.contains("std::io"));
    assert!(result.contains("std::path::PathBuf"));
    assert!(!result.contains("<<<<<<<"));
}

#[cfg(feature = "ast-rust")]
#[test]
fn headless_ast_partial_mixed_hunks_exits_1_and_preserves_ambiguous() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("lib.rs");
    std::fs::write(
        &file,
        "\
<<<<<<< HEAD
use std::collections::HashMap;
use std::io;
=======
use std::collections::HashMap;
use std::path::PathBuf;
>>>>>>> branch

<<<<<<< HEAD
fn greet() -> &'static str { \"ours\" }
=======
fn greet() -> &'static str { \"theirs\" }
>>>>>>> branch
",
    )
    .unwrap();

    let output = weavr_cmd()
        .args([
            "--headless",
            "--strategy=ast",
            "--partial",
            "--format=json",
            file.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    let json: Value = serde_json::from_slice(&output.stdout).expect("valid JSON");
    assert_eq!(json["results"][0]["hunks_resolved"], 1);
    assert_eq!(
        json["results"][0]["unresolved_hunks"],
        serde_json::json!([1])
    );
    assert_eq!(json["results"][0]["written"], true);
    assert_eq!(json["results"][0]["hunks"][0]["strategy"], "ast_merged");
    assert_eq!(json["results"][0]["hunks"][1]["strategy"], "unresolved");

    let result = std::fs::read_to_string(&file).unwrap();
    assert!(result.contains("std::io"));
    assert!(result.contains("std::path::PathBuf"));
    assert!(result.contains("<<<<<<< HEAD"));
    assert!(result.contains("\"ours\""));
    assert!(result.contains("\"theirs\""));
}

#[test]
fn headless_ast_unsupported_language_honors_fallback_and_fail_on_ambiguous() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("notes.txt");
    let conflicted = "\
before
<<<<<<< HEAD
ours
=======
theirs
>>>>>>> branch
after
";
    std::fs::write(&file, conflicted).unwrap();

    // --fail-on-ambiguous exits 1 without modifying the file
    let output = weavr_cmd()
        .args([
            "--headless",
            "--strategy=ast",
            "--fail-on-ambiguous",
            file.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), conflicted);

    // --fallback-strategy=right resolves using right and exits 0
    let output = weavr_cmd()
        .args([
            "--headless",
            "--strategy=ast",
            "--fallback-strategy=right",
            file.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0));
    let result = std::fs::read_to_string(&file).unwrap();
    assert!(result.contains("theirs"));
    assert!(!result.contains("ours"));
    assert!(!result.contains("<<<<<<<"));
}

// =========================================================================
// Resolve subcommand AST tests
// =========================================================================

#[cfg(feature = "ast-rust")]
#[test]
fn resolve_subcommand_accepts_ast_strategy() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("lib.rs");
    std::fs::write(
        &file,
        "\
<<<<<<< HEAD
use std::collections::HashMap;
use std::io;
=======
use std::collections::HashMap;
use std::path::PathBuf;
>>>>>>> branch

<<<<<<< HEAD
fn greet() -> &'static str { \"ours\" }
=======
fn greet() -> &'static str { \"theirs\" }
>>>>>>> branch
",
    )
    .unwrap();

    let resolutions = temp_file(
        r#"{"resolutions": [{"hunk_id": 0, "strategy": "ast"}, {"hunk_id": 1, "strategy": "right"}]}"#,
    );

    let output = weavr_cmd()
        .args([
            "resolve",
            "--format=json",
            "--resolutions",
            resolutions.path().to_str().unwrap(),
            file.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0));
    let json: Value = serde_json::from_slice(&output.stdout).expect("valid JSON");
    assert_eq!(json["results"][0]["resolved_hunks"], 2);
    assert_eq!(json["results"][0]["hunks"][0]["strategy"], "ast_merged");
    assert_eq!(json["results"][0]["hunks"][1]["strategy"], "right");

    let result = std::fs::read_to_string(&file).unwrap();
    assert!(result.contains("std::io"));
    assert!(result.contains("std::path::PathBuf"));
    assert!(result.contains("\"theirs\""));
    assert!(!result.contains("<<<<<<<"));
}

#[cfg(feature = "ast-rust")]
#[test]
fn merge_driver_ast_three_way_respects_deleted_import() {
    let base = temp_file("use std::collections::HashMap;\nuse std::fmt;\n\nfn main() {}\n");
    let ours = temp_file("use std::collections::HashMap;\nuse std::io;\n\nfn main() {}\n");
    let theirs = temp_file(
        "use std::collections::HashMap;\nuse std::fmt;\nuse std::path::PathBuf;\n\nfn main() {}\n",
    );

    let output = weavr_cmd()
        .args([
            "merge-driver",
            "--strategy=ast",
            base.path().to_str().unwrap(),
            ours.path().to_str().unwrap(),
            theirs.path().to_str().unwrap(),
            "7",
            "src/lib.rs",
        ])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0));
    let result = std::fs::read_to_string(ours.path()).unwrap();
    assert!(result.contains("std::collections::HashMap"));
    assert!(result.contains("std::io"));
    assert!(result.contains("std::path::PathBuf"));
    assert!(
        !result.contains("std::fmt"),
        "3-way AST merge should respect deletion from ours, got:\n{result}"
    );
    assert!(!result.contains("<<<<<<<"));
}

#[cfg(feature = "ast-rust")]
#[test]
fn headless_ast_fail_on_ambiguous_is_atomic_across_multiple_files() {
    let dir = tempfile::tempdir().unwrap();
    let resolvable = dir.path().join("lib.rs");
    let resolvable_original = "\
<<<<<<< HEAD
use std::collections::HashMap;
use std::io;
=======
use std::collections::HashMap;
use std::path::PathBuf;
>>>>>>> branch
";
    let unresolvable = dir.path().join("notes.txt");
    let unresolvable_original = "\
<<<<<<< HEAD
ours
=======
theirs
>>>>>>> branch
";
    std::fs::write(&resolvable, resolvable_original).unwrap();
    std::fs::write(&unresolvable, unresolvable_original).unwrap();

    let output = weavr_cmd()
        .args([
            "--headless",
            "--strategy=ast",
            "--fail-on-ambiguous",
            resolvable.to_str().unwrap(),
            unresolvable.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        std::fs::read_to_string(&resolvable).unwrap(),
        resolvable_original,
        "earlier file should not be modified when a later file fails --fail-on-ambiguous"
    );
    assert_eq!(
        std::fs::read_to_string(&unresolvable).unwrap(),
        unresolvable_original
    );
}
