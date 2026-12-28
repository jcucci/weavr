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

// =========================================================================
// Rust intra-declaration & manifest (TOML / JSON) AST integration tests
// =========================================================================

#[cfg(feature = "ast-rust")]
#[test]
fn headless_ast_resolves_rust_struct_enum_and_match_arm_fragments() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("service.rs");
    std::fs::write(
        &file,
        "\
pub struct Config {
    pub timeout_ms: u64,
<<<<<<< HEAD
    pub rate_limit_rps: u32,
=======
    pub max_payload_bytes: usize,
>>>>>>> branch
}

pub enum ServiceError {
    Internal(String),
<<<<<<< HEAD
    RateLimited { retry_after_ms: u64 },
=======
    QuotaExceeded { limit: usize },
>>>>>>> branch
}

pub fn should_retry(err: &ServiceError) -> bool {
    match err {
        ServiceError::Internal(_) => true,
<<<<<<< HEAD
        ServiceError::RateLimited { .. } => true,
=======
        ServiceError::QuotaExceeded { .. } => false,
>>>>>>> branch
    }
}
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
    assert_eq!(json["results"][0]["hunks_resolved"], 3);
    assert_eq!(
        json["results"][0]["unresolved_hunks"],
        serde_json::json!([])
    );

    let result = std::fs::read_to_string(&file).unwrap();
    assert!(!result.contains("<<<<<<<"));
    assert!(result.contains("    pub rate_limit_rps: u32,\n    pub max_payload_bytes: usize,"));
    assert!(result
        .contains("    RateLimited { retry_after_ms: u64 },\n    QuotaExceeded { limit: usize },"));
    assert!(result.contains(
        "        ServiceError::RateLimited { .. } => true,\n        ServiceError::QuotaExceeded { .. } => false,"
    ));
}

#[cfg(feature = "ast-toml")]
#[test]
fn headless_and_merge_driver_ast_merge_cargo_toml() {
    let dir = tempfile::tempdir().unwrap();
    let cargo = dir.path().join("Cargo.toml");
    std::fs::write(
        &cargo,
        "\
[package]
name = \"demo\"
version = \"0.1.0\"

[dependencies]
serde = \"1.0\"
<<<<<<< HEAD
tokio = { version = \"1\", features = [\"rt\"] }
=======
thiserror = \"2.0\"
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
            cargo.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0));
    let merged = std::fs::read_to_string(&cargo).unwrap();
    assert!(!merged.contains("<<<<<<<"));
    let parsed: toml::Table = toml::from_str(&merged).expect("merged Cargo.toml must be valid");
    let deps = parsed["dependencies"].as_table().unwrap();
    assert!(deps.contains_key("serde"));
    assert!(deps.contains_key("tokio"));
    assert!(deps.contains_key("thiserror"));

    // Also verify 3-way merge-driver respects deleted dependency in TOML
    let base = temp_file("[dependencies]\nserde = \"1.0\"\nold = \"0.1\"\n");
    let ours = temp_file("[dependencies]\nserde = \"1.0\"\ntokio = \"1.0\"\n");
    let theirs = temp_file("[dependencies]\nserde = \"1.0\"\nold = \"0.1\"\nthiserror = \"2.0\"\n");

    let md = weavr_cmd()
        .args([
            "merge-driver",
            "--strategy=ast",
            base.path().to_str().unwrap(),
            ours.path().to_str().unwrap(),
            theirs.path().to_str().unwrap(),
            "7",
            "Cargo.toml",
        ])
        .output()
        .unwrap();
    assert_eq!(md.status.code(), Some(0));
    let md_result = std::fs::read_to_string(ours.path()).unwrap();
    let md_parsed: toml::Table = toml::from_str(&md_result).expect("valid merged Cargo.toml");
    let md_deps = md_parsed["dependencies"].as_table().unwrap();
    assert!(md_deps.contains_key("serde"));
    assert!(md_deps.contains_key("tokio"));
    assert!(md_deps.contains_key("thiserror"));
    assert!(!md_deps.contains_key("old"));
}

#[cfg(feature = "ast-json")]
#[test]
fn headless_ast_merges_package_json_and_skips_lockfile() {
    let dir = tempfile::tempdir().unwrap();
    let pkg = dir.path().join("package.json");
    std::fs::write(
        &pkg,
        "\
{
  \"name\": \"demo\",
  \"dependencies\": {
    \"express\": \"^4.18.0\",
<<<<<<< HEAD
    \"lodash\": \"^4.17.21\",
    \"axios\": \"^1.6.0\"
=======
    \"lodash\": \"^4.17.21\",
    \"zod\": \"^3.22.0\"
>>>>>>> branch
  }
}
",
    )
    .unwrap();

    let output = weavr_cmd()
        .args([
            "--headless",
            "--strategy=ast",
            "--partial",
            "--format=json",
            pkg.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0));
    let merged = std::fs::read_to_string(&pkg).unwrap();
    assert!(!merged.contains("<<<<<<<"));
    let parsed: serde_json::Value =
        serde_json::from_str(&merged).expect("merged package.json must be valid JSON");
    assert_eq!(parsed["dependencies"]["express"], "^4.18.0");
    assert_eq!(parsed["dependencies"]["lodash"], "^4.17.21");
    assert_eq!(parsed["dependencies"]["axios"], "^1.6.0");
    assert_eq!(parsed["dependencies"]["zod"], "^3.22.0");

    // Verify package-lock.json is NOT structurally merged (preserves markers with exit 1)
    let lock = dir.path().join("package-lock.json");
    let lock_original = "\
{
  \"packages\": {
<<<<<<< HEAD
    \"a\": {}
=======
    \"b\": {}
>>>>>>> branch
  }
}
";
    std::fs::write(&lock, lock_original).unwrap();

    let lock_out = weavr_cmd()
        .args([
            "--headless",
            "--strategy=ast",
            "--partial",
            lock.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(lock_out.status.code(), Some(1));
    assert!(std::fs::read_to_string(&lock).unwrap().contains("<<<<<<<"));
}
