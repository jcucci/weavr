//! Integration tests for the upgraded `weavr inspect` and `weavr resolve`
//! multi-file, hash-guarded agent protocol.

use std::io::Write;
use std::path::Path;
use std::process::Command as StdCommand;

use assert_cmd::Command;
use serde_json::{json, Value};
use tempfile::NamedTempFile;

fn weavr_cmd() -> Command {
    Command::cargo_bin("weavr").unwrap()
}

const RUST_CONFLICT_A: &str = "\
line 1
line 2
line 3
line 4
<<<<<<< HEAD
fn alpha() -> i32 { 1 }
=======
fn alpha() -> i32 { 2 }
>>>>>>> branch
line 5
line 6
line 7
line 8
";

const TS_CONFLICT_B: &str = "\
const header = true;
<<<<<<< HEAD
export const value = \"left\";
=======
export const value = \"right\";
>>>>>>> branch
const footer = true;
";

fn run_git_ok(dir: &Path, args: &[&str]) {
    let out = StdCommand::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
}

fn init_git_repo_with_conflict() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    run_git_ok(dir.path(), &["init", "-q", "-b", "main"]);
    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(dir.path().join("src/a.rs"), "fn a() { 0 }\n").unwrap();
    std::fs::write(dir.path().join("src/b.ts"), "export const b = 0;\n").unwrap();
    run_git_ok(dir.path(), &["add", "."]);
    run_git_ok(dir.path(), &["commit", "-q", "-m", "base"]);

    run_git_ok(dir.path(), &["checkout", "-q", "-b", "feature"]);
    std::fs::write(dir.path().join("src/a.rs"), "fn a() { 2 }\n").unwrap();
    std::fs::write(dir.path().join("src/b.ts"), "export const b = 2;\n").unwrap();
    run_git_ok(dir.path(), &["commit", "-q", "-am", "feature"]);

    run_git_ok(dir.path(), &["checkout", "-q", "main"]);
    std::fs::write(dir.path().join("src/a.rs"), "fn a() { 1 }\n").unwrap();
    std::fs::write(dir.path().join("src/b.ts"), "export const b = 1;\n").unwrap();
    run_git_ok(dir.path(), &["commit", "-q", "-am", "main"]);

    // Merge fails with conflicts in both src/a.rs and src/b.ts
    let merge = StdCommand::new("git")
        .args(["merge", "feature"])
        .current_dir(dir.path())
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .output()
        .unwrap();
    assert!(!merge.status.success(), "expected merge conflict");

    dir
}

// =========================================================================
// inspect tests
// =========================================================================

#[test]
fn inspect_outputs_language_format_hash_and_context_lines() {
    let dir = tempfile::tempdir().unwrap();
    let rust_file = dir.path().join("lib.rs");
    std::fs::write(&rust_file, RUST_CONFLICT_A).unwrap();

    let output = weavr_cmd()
        .args([
            "inspect",
            "--context-lines",
            "4",
            rust_file.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert!(output.status.success());
    let json: Value = serde_json::from_slice(&output.stdout).expect("valid JSON");
    let files = json["files"].as_array().unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0]["language"], "rust");
    assert_eq!(files[0]["format"], "git");

    let hunk = &files[0]["hunks"][0];
    assert_eq!(hunk["id"], 0);
    let hash = hunk["content_hash"].as_str().expect("content_hash string");
    assert_eq!(hash.len(), 16);
    assert!(hash.chars().all(|c| c.is_ascii_hexdigit()));
    assert_eq!(hunk["context"]["before"].as_array().unwrap().len(), 4);
    assert_eq!(hunk["context"]["after"].as_array().unwrap().len(), 4);
    assert!(hunk.get("ast_preview").is_none());
}

#[test]
fn inspect_auto_discovers_conflicted_files_in_git_repo() {
    let dir = init_git_repo_with_conflict();

    let output = weavr_cmd()
        .args(["inspect", "--vcs", "git"])
        .current_dir(dir.path())
        .output()
        .unwrap();

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json: Value = serde_json::from_slice(&output.stdout).expect("valid JSON");
    let files = json["files"].as_array().unwrap();
    assert_eq!(files.len(), 2);

    let paths: Vec<&Path> = files
        .iter()
        .map(|f| Path::new(f["file"].as_str().unwrap()))
        .collect();
    assert!(paths.contains(&Path::new("src/a.rs")), "paths: {paths:?}");
    assert!(paths.contains(&Path::new("src/b.ts")), "paths: {paths:?}");

    for file in files {
        assert_eq!(file["format"], "git");
        let hunks = file["hunks"].as_array().unwrap();
        assert_eq!(hunks.len(), 1);
        assert_eq!(hunks[0]["content_hash"].as_str().unwrap().len(), 16);
    }
}

#[test]
fn inspect_detects_jj_formats_via_cli() {
    let dir = tempfile::tempdir().unwrap();
    let snap = dir.path().join("snap.rs");
    std::fs::write(
        &snap,
        "<<<<<<< Conflict 1 of 1\n+++++++ Side #1\nleft\n------- Base\nbase\n+++++++ Side #2\nright\n>>>>>>> Conflict 1 of 1\n",
    )
    .unwrap();
    let diff = dir.path().join("diff.go");
    std::fs::write(
        &diff,
        "<<<<<<< Conflict 1 of 1\n+++++++ Side #1\nleft\n%%%%%%% Side #2\n ctx\n-base\n+right\n>>>>>>> Conflict 1 of 1\n",
    )
    .unwrap();

    let output = weavr_cmd()
        .args(["inspect", snap.to_str().unwrap(), diff.to_str().unwrap()])
        .output()
        .unwrap();

    assert!(output.status.success());
    let json: Value = serde_json::from_slice(&output.stdout).expect("valid JSON");
    assert_eq!(json["files"][0]["language"], "rust");
    assert_eq!(json["files"][0]["format"], "jj_snapshot");
    assert_eq!(json["files"][1]["language"], "go");
    assert_eq!(json["files"][1]["format"], "jj_diff");
}

#[cfg(feature = "ast-rust")]
#[test]
fn inspect_include_ast_preview_with_ast_enabled() {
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
fn foo() -> i32 { 1 }
=======
fn foo() -> i32 { 2 }
>>>>>>> branch
",
    )
    .unwrap();

    let output = weavr_cmd()
        .args(["inspect", "--include-ast-preview", file.to_str().unwrap()])
        .output()
        .unwrap();

    assert!(output.status.success());
    let json: Value = serde_json::from_slice(&output.stdout).expect("valid JSON");
    let hunks = json["files"][0]["hunks"].as_array().unwrap();
    assert_eq!(hunks.len(), 2);

    assert_eq!(hunks[0]["ast_preview"]["available"], true);
    let merged = hunks[0]["ast_preview"]["content"].as_str().unwrap();
    assert!(merged.contains("std::io"));
    assert!(merged.contains("std::path::PathBuf"));
    assert!(hunks[0]["ast_preview"]["confidence"].is_u64());

    assert_eq!(hunks[1]["ast_preview"]["available"], false);
    assert!(hunks[1]["ast_preview"].get("content").is_none());
    assert!(hunks[1]["ast_preview"]["reason"].is_string());
}

#[cfg(not(feature = "ast"))]
#[test]
fn inspect_include_ast_preview_without_ast_feature() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("lib.rs");
    std::fs::write(&file, RUST_CONFLICT_A).unwrap();

    let output = weavr_cmd()
        .args(["inspect", "--include-ast-preview", file.to_str().unwrap()])
        .output()
        .unwrap();

    assert!(output.status.success());
    let json: Value = serde_json::from_slice(&output.stdout).expect("valid JSON");
    let preview = &json["files"][0]["hunks"][0]["ast_preview"];
    assert_eq!(preview["available"], false);
    assert!(preview["reason"].as_str().unwrap().contains("not enabled"));
}

// =========================================================================
// resolve tests: multi-file, single-file, stdin, hash-guard, metadata
// =========================================================================

#[test]
fn inspect_then_resolve_multi_file_manifest_with_hashes_and_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let file_a = dir.path().join("a.rs");
    let file_b = dir.path().join("b.ts");
    std::fs::write(&file_a, RUST_CONFLICT_A).unwrap();
    std::fs::write(&file_b, TS_CONFLICT_B).unwrap();

    // Step 1: inspect both files to get their content_hashes
    let inspect_out = weavr_cmd()
        .args([
            "inspect",
            file_a.to_str().unwrap(),
            file_b.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(inspect_out.status.success());
    let inspect_json: Value = serde_json::from_slice(&inspect_out.stdout).unwrap();
    let hash_a = inspect_json["files"][0]["hunks"][0]["content_hash"]
        .as_str()
        .unwrap();
    let hash_b = inspect_json["files"][1]["hunks"][0]["content_hash"]
        .as_str()
        .unwrap();

    // Step 2: build multi-file manifest with expected_hash, confidence, rationale
    let manifest = json!({
        "version": 1,
        "files": [
            {
                "path": file_a,
                "resolutions": [
                    {
                        "hunk_id": 0,
                        "expected_hash": hash_a,
                        "strategy": "manual",
                        "content": "fn alpha() -> i32 { 3 }",
                        "confidence": 92,
                        "rationale": "Combined both numeric values"
                    }
                ]
            },
            {
                "path": file_b,
                "resolutions": [
                    {
                        "hunk_id": 0,
                        "expected_hash": hash_b,
                        "strategy": "right",
                        "confidence": 88,
                        "rationale": "Prefer incoming TypeScript export"
                    }
                ]
            }
        ]
    });

    let mut manifest_file = NamedTempFile::new().unwrap();
    write!(manifest_file, "{manifest}").unwrap();
    manifest_file.flush().unwrap();

    // Step 3: resolve WITHOUT passing FILE... args
    let resolve_out = weavr_cmd()
        .args([
            "resolve",
            "--format=json",
            "--resolutions",
            manifest_file.path().to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert!(
        resolve_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&resolve_out.stderr)
    );

    let resolve_json: Value = serde_json::from_slice(&resolve_out.stdout).unwrap();
    let results = resolve_json["results"].as_array().unwrap();
    assert_eq!(results.len(), 2);

    assert_eq!(results[0]["resolved_hunks"], 1);
    assert_eq!(results[0]["written"], true);
    assert_eq!(results[0]["hunks"][0]["strategy"], "manual");
    assert_eq!(results[0]["hunks"][0]["confidence"], 92);
    assert_eq!(
        results[0]["hunks"][0]["rationale"],
        "Combined both numeric values"
    );

    assert_eq!(results[1]["resolved_hunks"], 1);
    assert_eq!(results[1]["written"], true);
    assert_eq!(results[1]["hunks"][0]["strategy"], "right");
    assert_eq!(results[1]["hunks"][0]["confidence"], 88);
    assert_eq!(
        results[1]["hunks"][0]["rationale"],
        "Prefer incoming TypeScript export"
    );

    // Verify both files were written accurately
    let content_a = std::fs::read_to_string(&file_a).unwrap();
    assert!(content_a.contains("fn alpha() -> i32 { 3 }"));
    assert!(!content_a.contains("<<<<<<<"));

    let content_b = std::fs::read_to_string(&file_b).unwrap();
    assert!(content_b.contains("export const value = \"right\";"));
    assert!(!content_b.contains("<<<<<<<"));
}

#[test]
fn resolve_single_file_backwards_compatible_and_stdin() {
    let dir = tempfile::tempdir().unwrap();
    let file_a = dir.path().join("a.rs");
    std::fs::write(&file_a, RUST_CONFLICT_A).unwrap();

    let payload = json!({
        "resolutions": [
            {
                "hunk_id": 0,
                "strategy": "left",
                "confidence": 99,
                "rationale": "Keep HEAD implementation"
            }
        ]
    });

    let output = weavr_cmd()
        .args([
            "resolve",
            "--format=json",
            "--resolutions",
            "-",
            file_a.to_str().unwrap(),
        ])
        .write_stdin(payload.to_string())
        .output()
        .unwrap();

    assert!(output.status.success());
    let json: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["results"][0]["resolved_hunks"], 1);
    assert_eq!(json["results"][0]["hunks"][0]["confidence"], 99);
    assert_eq!(
        json["results"][0]["hunks"][0]["rationale"],
        "Keep HEAD implementation"
    );

    let content = std::fs::read_to_string(&file_a).unwrap();
    assert!(content.contains("fn alpha() -> i32 { 1 }"));
    assert!(!content.contains("<<<<<<<"));
}

#[test]
fn resolve_multi_file_manifest_via_stdin_without_file_args() {
    let dir = tempfile::tempdir().unwrap();
    let file_a = dir.path().join("a.rs");
    let file_b = dir.path().join("b.ts");
    std::fs::write(&file_a, RUST_CONFLICT_A).unwrap();
    std::fs::write(&file_b, TS_CONFLICT_B).unwrap();

    let manifest = json!({
        "version": 1,
        "files": [
            {
                "path": file_a,
                "resolutions": [{"hunk_id": 0, "strategy": "left"}]
            },
            {
                "path": file_b,
                "resolutions": [{"hunk_id": 0, "strategy": "right"}]
            }
        ]
    });

    let output = weavr_cmd()
        .args(["resolve", "--format=json", "--resolutions", "-"])
        .write_stdin(manifest.to_string())
        .output()
        .unwrap();

    assert!(output.status.success());
    let json: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["results"].as_array().unwrap().len(), 2);
    assert!(std::fs::read_to_string(&file_a)
        .unwrap()
        .contains("fn alpha() -> i32 { 1 }"));
    assert!(std::fs::read_to_string(&file_b)
        .unwrap()
        .contains("export const value = \"right\";"));
}

#[test]
fn resolve_hash_mismatch_aborts_atomically_with_json_error_and_no_disk_writes() {
    let dir = tempfile::tempdir().unwrap();
    let file_a = dir.path().join("a.rs");
    let file_b = dir.path().join("b.ts");
    std::fs::write(&file_a, RUST_CONFLICT_A).unwrap();
    std::fs::write(&file_b, TS_CONFLICT_B).unwrap();

    // Get real hash for file_a, use stale hash for file_b
    let inspect_out = weavr_cmd()
        .args(["inspect", file_a.to_str().unwrap()])
        .output()
        .unwrap();
    let inspect_json: Value = serde_json::from_slice(&inspect_out.stdout).unwrap();
    let valid_hash_a = inspect_json["files"][0]["hunks"][0]["content_hash"]
        .as_str()
        .unwrap();

    let manifest = json!({
        "version": 1,
        "files": [
            {
                "path": file_a,
                "resolutions": [
                    {"hunk_id": 0, "expected_hash": valid_hash_a, "strategy": "left"}
                ]
            },
            {
                "path": file_b,
                "resolutions": [
                    {"hunk_id": 0, "expected_hash": "0000000000000000", "strategy": "right"}
                ]
            }
        ]
    });

    let output = weavr_cmd()
        .args(["resolve", "--format=json", "--resolutions", "-"])
        .write_stdin(manifest.to_string())
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());

    let err_json: Value =
        serde_json::from_slice(&output.stderr).expect("stderr should contain JSON error");
    let err_msg = err_json["error"].as_str().unwrap();
    assert!(err_msg.contains("Hash mismatch"), "err: {err_msg}");

    // Verify neither file_a nor file_b was modified on disk
    assert_eq!(std::fs::read_to_string(&file_a).unwrap(), RUST_CONFLICT_A);
    assert_eq!(std::fs::read_to_string(&file_b).unwrap(), TS_CONFLICT_B);
}

#[test]
fn resolve_auto_discovered_git_conflicts_end_to_end() {
    let dir = init_git_repo_with_conflict();

    // 1. Auto-discover conflicted files via `weavr inspect`
    let inspect_out = weavr_cmd()
        .args(["inspect", "--vcs", "git"])
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert!(inspect_out.status.success());
    let inspect_json: Value = serde_json::from_slice(&inspect_out.stdout).unwrap();
    let inspected_files = inspect_json["files"].as_array().unwrap();
    assert_eq!(inspected_files.len(), 2);

    // 2. Build a hash-guarded multi-file manifest directly from inspect output
    let manifest_files: Vec<Value> = inspected_files
        .iter()
        .map(|f| {
            let path = f["file"].as_str().unwrap();
            let hash = f["hunks"][0]["content_hash"].as_str().unwrap();
            json!({
                "path": path,
                "resolutions": [
                    {
                        "hunk_id": 0,
                        "expected_hash": hash,
                        "strategy": "right",
                        "confidence": 95,
                        "rationale": "Accept feature branch change"
                    }
                ]
            })
        })
        .collect();
    let manifest = json!({
        "version": 1,
        "files": manifest_files
    });

    // 3. Apply the manifest via stdin with no FILE... args
    let resolve_out = weavr_cmd()
        .args(["resolve", "--format=json", "--resolutions", "-"])
        .current_dir(dir.path())
        .write_stdin(manifest.to_string())
        .output()
        .unwrap();
    assert!(
        resolve_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&resolve_out.stderr)
    );

    // 4. Verify both files are resolved without conflict markers
    let content_a = std::fs::read_to_string(dir.path().join("src/a.rs")).unwrap();
    let content_b = std::fs::read_to_string(dir.path().join("src/b.ts")).unwrap();
    assert_eq!(content_a.trim(), "fn a() { 2 }");
    assert!(!content_a.contains("<<<<<<<"));
    assert_eq!(content_b.trim(), "export const b = 2;");
    assert!(!content_b.contains("<<<<<<<"));
}

#[test]
fn resolve_manifest_filtered_by_explicit_cli_file_arg() {
    let dir = tempfile::tempdir().unwrap();
    let file_a = dir.path().join("a.rs");
    let file_b = dir.path().join("b.ts");
    std::fs::write(&file_a, RUST_CONFLICT_A).unwrap();
    std::fs::write(&file_b, TS_CONFLICT_B).unwrap();

    let manifest = json!({
        "version": 1,
        "files": [
            {
                "path": file_a,
                "resolutions": [{"hunk_id": 0, "strategy": "left"}]
            },
            {
                "path": file_b,
                "resolutions": [{"hunk_id": 0, "strategy": "right"}]
            }
        ]
    });

    // Pass only file_a on CLI — only file_a should be resolved, file_b untouched
    let output = weavr_cmd()
        .args([
            "resolve",
            "--format=json",
            "--resolutions",
            "-",
            file_a.to_str().unwrap(),
        ])
        .write_stdin(manifest.to_string())
        .output()
        .unwrap();

    assert!(output.status.success());
    let json: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["results"].as_array().unwrap().len(), 1);

    assert!(std::fs::read_to_string(&file_a)
        .unwrap()
        .contains("fn alpha() -> i32 { 1 }"));
    assert_eq!(std::fs::read_to_string(&file_b).unwrap(), TS_CONFLICT_B);
}

#[test]
fn inspect_and_resolve_from_subdirectory_ignores_decoy_file() {
    let dir = init_git_repo_with_conflict();
    let subdir = dir.path().join("sub");
    // Create a decoy file at sub/src/a.rs that must NOT be read instead of repo-root src/a.rs
    std::fs::create_dir_all(subdir.join("src")).unwrap();
    std::fs::write(subdir.join("src/a.rs"), "decoy content\n").unwrap();

    // 1. Inspect from subdirectory
    let inspect_out = weavr_cmd()
        .args(["inspect", "--vcs", "git"])
        .current_dir(&subdir)
        .output()
        .unwrap();
    assert!(
        inspect_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&inspect_out.stderr)
    );
    let inspect_json: Value = serde_json::from_slice(&inspect_out.stdout).unwrap();
    let inspected_files = inspect_json["files"].as_array().unwrap();
    assert_eq!(inspected_files.len(), 2);

    // Every discovered file should have 1 conflict hunk (proving decoy was NOT read)
    for file in inspected_files {
        assert_eq!(file["hunks"].as_array().unwrap().len(), 1);
    }

    // 2. Feed inspect paths straight into resolve from the same subdirectory
    let manifest_files: Vec<Value> = inspected_files
        .iter()
        .map(|f| {
            json!({
                "path": f["file"],
                "resolutions": [{
                    "hunk_id": 0,
                    "expected_hash": f["hunks"][0]["content_hash"],
                    "strategy": "left"
                }]
            })
        })
        .collect();
    let manifest = json!({"version": 1, "files": manifest_files});

    let resolve_out = weavr_cmd()
        .args(["resolve", "--format=json", "--resolutions", "-"])
        .current_dir(&subdir)
        .write_stdin(manifest.to_string())
        .output()
        .unwrap();
    assert!(
        resolve_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&resolve_out.stderr)
    );

    // Real repo files resolved; decoy file untouched
    assert_eq!(
        std::fs::read_to_string(dir.path().join("src/a.rs"))
            .unwrap()
            .trim(),
        "fn a() { 1 }"
    );
    assert_eq!(
        std::fs::read_to_string(subdir.join("src/a.rs")).unwrap(),
        "decoy content\n"
    );
}

#[test]
fn resolve_rejects_aliased_duplicate_paths_in_manifest() {
    let dir = tempfile::tempdir().unwrap();
    let file_a = dir.path().join("a.rs");
    std::fs::write(&file_a, RUST_CONFLICT_A).unwrap();

    let manifest = json!({
        "version": 1,
        "files": [
            {"path": "a.rs", "resolutions": [{"hunk_id": 0, "strategy": "left"}]},
            {"path": "./a.rs", "resolutions": [{"hunk_id": 0, "strategy": "right"}]}
        ]
    });

    let output = weavr_cmd()
        .args(["resolve", "--format=json", "--resolutions", "-"])
        .current_dir(dir.path())
        .write_stdin(manifest.to_string())
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(2));
    let err_json: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert!(err_json["error"]
        .as_str()
        .unwrap()
        .contains("duplicate target file"));
    assert_eq!(std::fs::read_to_string(&file_a).unwrap(), RUST_CONFLICT_A);
}

#[test]
fn resolve_partial_rejects_conflict_markers_in_manual_resolution() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("multi.rs");
    let two_hunks = "\
<<<<<<< HEAD
a1
=======
b1
>>>>>>> branch
middle
<<<<<<< HEAD
a2
=======
b2
>>>>>>> branch
";
    std::fs::write(&file, two_hunks).unwrap();

    // Only resolve hunk 0 (partial), but inject conflict markers into manual content
    let payload = json!({
        "resolutions": [{
            "hunk_id": 0,
            "strategy": "manual",
            "content": "<<<<<<< HEAD\nbroken\n=======\nstill broken\n>>>>>>> branch"
        }]
    });

    let output = weavr_cmd()
        .args([
            "resolve",
            "--format=json",
            "--resolutions",
            "-",
            file.to_str().unwrap(),
        ])
        .write_stdin(payload.to_string())
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(2));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), two_hunks);
}

#[test]
fn resolve_skips_write_when_zero_hunks_resolved() {
    let dir = tempfile::tempdir().unwrap();
    let clean_file = dir.path().join("clean.rs");
    std::fs::write(&clean_file, "fn clean() {}\n").unwrap();

    let manifest = json!({
        "version": 1,
        "files": [{"path": clean_file, "resolutions": []}]
    });

    let output = weavr_cmd()
        .args(["resolve", "--format=json", "--resolutions", "-"])
        .write_stdin(manifest.to_string())
        .output()
        .unwrap();

    assert!(output.status.success());
    let json: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["results"][0]["written"], false);
    assert_eq!(json["results"][0]["resolved_hunks"], 0);
}

#[test]
fn inspect_without_ast_preview_ignores_broken_weavr_toml() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(".weavr.toml"), "not = [valid toml").unwrap();
    let file = dir.path().join("a.rs");
    std::fs::write(&file, RUST_CONFLICT_A).unwrap();

    let output = weavr_cmd()
        .args(["inspect", file.to_str().unwrap()])
        .current_dir(dir.path())
        .output()
        .unwrap();

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["files"][0]["hunks"].as_array().unwrap().len(), 1);
}

// =========================================================================
// TUI --proposals tests
// =========================================================================

#[test]
fn proposals_clean_files_succeed_without_tty() {
    let dir = tempfile::tempdir().unwrap();
    let clean_file = dir.path().join("clean.rs");
    std::fs::write(&clean_file, "fn clean() {}\n").unwrap();

    let manifest = json!({
        "version": 1,
        "files": [{"path": clean_file, "resolutions": []}]
    });

    let output = weavr_cmd()
        .args(["--proposals", "-"])
        .write_stdin(manifest.to_string())
        .output()
        .unwrap();

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("unchanged (0 conflicts)"),
        "expected unchanged message, got: {stdout}"
    );
    assert_eq!(
        std::fs::read_to_string(&clean_file).unwrap(),
        "fn clean() {}\n"
    );
}

#[test]
fn proposals_rejects_manual_conflict_markers_before_tui() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.rs");
    std::fs::write(&file, RUST_CONFLICT_A).unwrap();

    let manifest = json!({
        "version": 1,
        "files": [
            {
                "path": file,
                "resolutions": [
                    {
                        "hunk_id": 0,
                        "strategy": "manual",
                        "content": "<<<<<<< HEAD\nbad\n=======\nmarker\n>>>>>>> branch"
                    }
                ]
            }
        ]
    });

    let output = weavr_cmd()
        .args(["--proposals", "-"])
        .write_stdin(manifest.to_string())
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("conflict markers"),
        "expected conflict markers error, got: {stderr}"
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), RUST_CONFLICT_A);
}

#[test]
fn proposals_stdin_conflicted_file_requires_interactive_tty() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.rs");
    std::fs::write(&file, RUST_CONFLICT_A).unwrap();

    let manifest = json!({
        "version": 1,
        "files": [
            {
                "path": file,
                "resolutions": [
                    {
                        "hunk_id": 0,
                        "strategy": "manual",
                        "content": "fn alpha() -> i32 { 3 }",
                        "confidence": 92,
                        "rationale": "Merged both values"
                    }
                ]
            }
        ]
    });

    let output = weavr_cmd()
        .args(["--proposals", "-"])
        .write_stdin(manifest.to_string())
        .output()
        .unwrap();

    // Non-TTY child process should exit with error code 2 and a clear message
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("interactive terminal"),
        "expected interactive terminal error, got: {stderr}"
    );
    // Original file must remain untouched
    assert_eq!(std::fs::read_to_string(&file).unwrap(), RUST_CONFLICT_A);
}

#[test]
fn proposals_rejects_json_format() {
    let manifest_file = NamedTempFile::new().unwrap();
    let output = weavr_cmd()
        .args([
            "--format=json",
            "--proposals",
            manifest_file.path().to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(2));
}

#[test]
fn proposals_warns_on_stale_hash_without_modifying_file() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.rs");
    std::fs::write(&file, RUST_CONFLICT_A).unwrap();

    let manifest = json!({
        "version": 1,
        "files": [
            {
                "path": file,
                "resolutions": [
                    {
                        "hunk_id": 0,
                        "expected_hash": "0000000000000000",
                        "strategy": "left"
                    }
                ]
            }
        ]
    });

    let mut manifest_file = NamedTempFile::new().unwrap();
    write!(manifest_file, "{manifest}").unwrap();

    let output = weavr_cmd()
        .args(["--proposals", manifest_file.path().to_str().unwrap()])
        .output()
        .unwrap();

    // Fails because stdout is not a TTY, but logs the stale-proposal warning first
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("proposal is stale"),
        "expected stale warning on stderr, got: {stderr}"
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), RUST_CONFLICT_A);
}

// =========================================================================
// Compound `inspect --apply-ast` & post-resolve `remaining_repo_conflicts`
// =========================================================================

#[cfg(feature = "ast-rust")]
fn write_mixed_ast_tree(dir: &Path, extra_use: Option<&str>, label: &str) {
    let extra = extra_use.map_or(String::new(), |u| format!("use {u};\n"));
    std::fs::write(
        dir.join("src/imports.rs"),
        format!("use std::collections::HashMap;\n{extra}\npub fn keep() {{}}\n"),
    )
    .unwrap();
    std::fs::write(
        dir.join("src/mixed.rs"),
        format!(
            "use std::collections::HashMap;\n{extra}\nfn pad1() {{}}\nfn pad2() {{}}\nfn pad3() {{}}\nfn pad4() {{}}\npub fn greet() -> &'static str {{\n    \"{label}\"\n}}\n"
        ),
    )
    .unwrap();
    std::fs::write(
        dir.join("src/semantic.ts"),
        format!("export function getLabel(): string {{\n  return \"{label}\";\n}}\n"),
    )
    .unwrap();
}

#[cfg(feature = "ast-rust")]
fn init_git_repo_with_mixed_ast_conflicts() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    run_git_ok(dir.path(), &["init", "-q", "-b", "main"]);
    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    write_mixed_ast_tree(dir.path(), None, "base");
    run_git_ok(dir.path(), &["add", "."]);
    run_git_ok(dir.path(), &["commit", "-q", "-m", "base"]);

    run_git_ok(dir.path(), &["checkout", "-q", "-b", "feature"]);
    write_mixed_ast_tree(dir.path(), Some("std::path::PathBuf"), "feature");
    run_git_ok(dir.path(), &["commit", "-q", "-am", "feature"]);

    run_git_ok(dir.path(), &["checkout", "-q", "main"]);
    write_mixed_ast_tree(dir.path(), Some("std::io"), "main");
    run_git_ok(dir.path(), &["commit", "-q", "-am", "main"]);

    let merge = StdCommand::new("git")
        .args(["merge", "feature"])
        .current_dir(dir.path())
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .output()
        .unwrap();
    assert!(!merge.status.success(), "expected merge conflict");
    dir
}

#[cfg(feature = "ast-rust")]
fn git_porcelain_status(dir: &Path, path: &str) -> String {
    let out = StdCommand::new("git")
        .args(["status", "--porcelain", path])
        .current_dir(dir)
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[cfg(feature = "ast-rust")]
fn build_right_manifest(remaining_files: &[Value]) -> Value {
    let files: Vec<Value> = remaining_files
        .iter()
        .map(|f| {
            json!({
                "path": f["file"],
                "resolutions": [{
                    "hunk_id": f["hunks"][0]["id"],
                    "expected_hash": f["hunks"][0]["content_hash"],
                    "strategy": "right"
                }]
            })
        })
        .collect();
    json!({ "version": 1, "files": files })
}

#[cfg(feature = "ast-rust")]
#[test]
fn compound_inspect_apply_ast_git_two_turn_workflow_and_no_stage() {
    let dir = init_git_repo_with_mixed_ast_conflicts();
    std::fs::write(dir.path().join(".weavr.toml"), "[git]\nauto_stage = true\n").unwrap();

    // Turn 1: compound discovery + AST partial pass + re-indexed remaining inspection
    let output = weavr_cmd()
        .args([
            "inspect",
            "--apply-ast",
            "--no-stage",
            "--context-lines",
            "8",
            "--vcs",
            "git",
        ])
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let json: Value = serde_json::from_slice(&output.stdout).expect("valid JSON");
    let ast_results = json["ast_merge"]["results"].as_array().unwrap();
    let find_ast = |p: &str| {
        ast_results
            .iter()
            .find(|r| r["path"].as_str().unwrap().replace('\\', "/") == p)
            .unwrap()
    };
    assert_eq!(find_ast("src/imports.rs")["hunks_resolved"], 1);
    assert_eq!(find_ast("src/imports.rs")["unresolved_hunks"], json!([]));
    assert_eq!(find_ast("src/mixed.rs")["hunks_resolved"], 1);
    assert_eq!(find_ast("src/mixed.rs")["unresolved_hunks"], json!([1]));
    assert_eq!(find_ast("src/semantic.ts")["hunks_resolved"], 0);
    assert_eq!(find_ast("src/semantic.ts")["written"], false);

    // Fully AST-resolved file omitted; remaining files re-indexed from 0 matching disk
    let remaining_files = json["files"].as_array().unwrap();
    assert_eq!(remaining_files.len(), 2);
    let mixed = remaining_files
        .iter()
        .find(|f| f["file"].as_str().unwrap().replace('\\', "/") == "src/mixed.rs")
        .unwrap();
    assert_eq!(mixed["hunks"][0]["id"], 0);

    let fresh = weavr_cmd()
        .args(["inspect", "--context-lines", "8", "src/mixed.rs"])
        .current_dir(dir.path())
        .output()
        .unwrap();
    let fresh_json: Value = serde_json::from_slice(&fresh.stdout).unwrap();
    assert_eq!(
        mixed["hunks"][0]["content_hash"],
        fresh_json["files"][0]["hunks"][0]["content_hash"]
    );
    assert!(std::fs::read_to_string(dir.path().join("src/imports.rs"))
        .unwrap()
        .ends_with('\n'));
    assert!(git_porcelain_status(dir.path(), "src/imports.rs").starts_with("UU"));

    // Turn 2: feed compound inspect hashes straight into `weavr resolve`
    let resolve_json = run_resolve_json(
        dir.path(),
        &["--fail-on-ambiguous"],
        &build_right_manifest(remaining_files),
    );
    assert_eq!(
        resolve_json["remaining_repo_conflicts"]["total_conflicts"],
        0
    );
    assert_eq!(resolve_json["remaining_repo_conflicts"]["files"], json!([]));
    assert!(std::fs::read_to_string(dir.path().join("src/mixed.rs"))
        .unwrap()
        .ends_with('\n'));
    assert!(std::fs::read_to_string(dir.path().join("src/semantic.ts"))
        .unwrap()
        .ends_with('\n'));
}

#[cfg(feature = "ast-rust")]
#[test]
fn compound_inspect_apply_ast_dry_run_and_auto_stage_in_git() {
    let dir = init_git_repo_with_mixed_ast_conflicts();
    let imports_before = std::fs::read_to_string(dir.path().join("src/imports.rs")).unwrap();
    let mixed_before = std::fs::read_to_string(dir.path().join("src/mixed.rs")).unwrap();

    // 1. --dry-run previews AST merge and simulated remaining hunks without writing disk
    let dry_out = weavr_cmd()
        .args(["inspect", "--apply-ast", "--dry-run", "--vcs", "git"])
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert!(dry_out.status.success());
    let dry_json: Value = serde_json::from_slice(&dry_out.stdout).unwrap();
    for r in dry_json["ast_merge"]["results"].as_array().unwrap() {
        assert_eq!(r["written"], false);
    }
    let dry_remaining = dry_json["files"].as_array().unwrap();
    assert_eq!(dry_remaining.len(), 2);
    let dry_mixed = dry_remaining
        .iter()
        .find(|f| f["file"].as_str().unwrap().replace('\\', "/") == "src/mixed.rs")
        .unwrap();
    assert_eq!(dry_mixed["hunks"].as_array().unwrap().len(), 1);
    assert_eq!(dry_mixed["hunks"][0]["id"], 0);
    assert_eq!(
        std::fs::read_to_string(dir.path().join("src/imports.rs")).unwrap(),
        imports_before
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("src/mixed.rs")).unwrap(),
        mixed_before
    );

    // 2. --auto-stage stages only fully AST-resolved files (src/imports.rs), not partial (src/mixed.rs)
    let staged_out = weavr_cmd()
        .args(["inspect", "--apply-ast", "--auto-stage", "--vcs", "git"])
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert!(staged_out.status.success());
    assert!(!git_porcelain_status(dir.path(), "src/imports.rs").starts_with("UU"));
    assert!(git_porcelain_status(dir.path(), "src/mixed.rs").starts_with("UU"));
}

fn run_resolve_json(dir: &Path, extra_args: &[&str], manifest: &Value) -> Value {
    let mut args = vec![
        "resolve",
        "--vcs",
        "git",
        "--format=json",
        "--resolutions",
        "-",
    ];
    args.extend_from_slice(extra_args);
    let out = weavr_cmd()
        .args(args)
        .current_dir(dir)
        .write_stdin(manifest.to_string())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn resolve_reports_partial_and_clean_remaining_repo_conflicts_and_omits_on_dry_run() {
    let dir = init_git_repo_with_conflict();
    let resolve_a = json!({
        "version": 1,
        "files": [{ "path": "src/a.rs", "resolutions": [{ "hunk_id": 0, "strategy": "left" }] }]
    });
    let resolve_b = json!({
        "version": 1,
        "files": [{ "path": "src/b.ts", "resolutions": [{ "hunk_id": 0, "strategy": "right" }] }]
    });

    // Dry-run omits remaining_repo_conflicts
    let dry_json = run_resolve_json(dir.path(), &["--dry-run"], &resolve_a);
    assert!(dry_json.get("remaining_repo_conflicts").is_none());

    // Resolve only src/a.rs -> remaining_repo_conflicts reports src/b.ts only
    let first_json = run_resolve_json(dir.path(), &[], &resolve_a);
    assert_eq!(first_json["remaining_repo_conflicts"]["total_conflicts"], 1);
    let rem = first_json["remaining_repo_conflicts"]["files"]
        .as_array()
        .unwrap();
    assert_eq!(rem.len(), 1);
    assert_eq!(
        rem[0]["path"].as_str().unwrap().replace('\\', "/"),
        "src/b.ts"
    );
    assert_eq!(rem[0]["conflict_count"], 1);

    // Resolve src/b.ts -> remaining_repo_conflicts reports 0 total and empty files
    let second_json = run_resolve_json(dir.path(), &[], &resolve_b);
    assert_eq!(
        second_json["remaining_repo_conflicts"]["total_conflicts"],
        0
    );
    assert_eq!(second_json["remaining_repo_conflicts"]["files"], json!([]));
}

#[cfg(all(feature = "jj", feature = "ast-rust"))]
fn init_jj_repo_with_mixed_ast_conflict() -> Option<tempfile::TempDir> {
    let jj_ok = StdCommand::new("jj")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success());
    if !jj_ok {
        return None;
    }

    let dir = tempfile::tempdir().unwrap();
    let run_jj = |args: &[&str]| {
        let out = StdCommand::new("jj")
            .args(args)
            .current_dir(dir.path())
            .env("JJ_USER", "Test")
            .env("JJ_EMAIL", "test@example.com")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "jj {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };

    run_jj(&["git", "init"]);
    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    let lib_src = |extra: &str, label: &str| {
        format!(
            "use std::collections::HashMap;\n{extra}\nfn pad1() {{}}\nfn pad2() {{}}\nfn pad3() {{}}\nfn pad4() {{}}\npub fn greet() -> &'static str {{\n    \"{label}\"\n}}\n"
        )
    };
    std::fs::write(dir.path().join("src/lib.rs"), lib_src("", "base")).unwrap();
    run_jj(&["commit", "-m", "base"]);

    std::fs::write(
        dir.path().join("src/lib.rs"),
        lib_src("use std::io;\n", "left"),
    )
    .unwrap();
    run_jj(&["describe", "-m", "left"]);
    run_jj(&["bookmark", "create", "left"]);

    run_jj(&["new", "@-"]);
    std::fs::write(
        dir.path().join("src/lib.rs"),
        lib_src("use std::path::PathBuf;\n", "right"),
    )
    .unwrap();
    run_jj(&["describe", "-m", "right"]);
    run_jj(&["bookmark", "create", "right"]);
    run_jj(&["new", "left", "right"]);

    Some(dir)
}

#[cfg(all(feature = "jj", feature = "ast-rust"))]
#[test]
fn compound_inspect_apply_ast_and_resolve_in_jj_repo() {
    let Some(dir) = init_jj_repo_with_mixed_ast_conflict() else {
        eprintln!("skipping: jj not available");
        return;
    };

    let out = weavr_cmd()
        .args([
            "inspect",
            "--apply-ast",
            "--no-stage",
            "--context-lines",
            "8",
            "--vcs",
            "jj",
        ])
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let json: Value = serde_json::from_slice(&out.stdout).expect("valid JSON");
    assert_eq!(json["ast_merge"]["results"][0]["hunks_resolved"], 1);
    assert_eq!(
        json["ast_merge"]["results"][0]["unresolved_hunks"],
        json!([1])
    );
    let files = json["files"].as_array().unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0]["hunks"][0]["id"], 0);
    let hash = files[0]["hunks"][0]["content_hash"].as_str().unwrap();

    let disk = std::fs::read_to_string(dir.path().join("src/lib.rs")).unwrap();
    assert!(
        disk.ends_with('\n') && disk.contains("std::io") && disk.contains("std::path::PathBuf")
    );

    let manifest = json!({
        "version": 1,
        "files": [{
            "path": files[0]["file"],
            "resolutions": [{
                "hunk_id": 0,
                "expected_hash": hash,
                "strategy": "manual",
                "content": "    \"merged\""
            }]
        }]
    });
    let resolve_out = weavr_cmd()
        .args([
            "resolve",
            "--vcs",
            "jj",
            "--fail-on-ambiguous",
            "--format=json",
            "--resolutions",
            "-",
        ])
        .current_dir(dir.path())
        .write_stdin(manifest.to_string())
        .output()
        .unwrap();
    assert!(
        resolve_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&resolve_out.stderr)
    );
    let resolve_json: Value = serde_json::from_slice(&resolve_out.stdout).unwrap();
    assert_eq!(
        resolve_json["remaining_repo_conflicts"]["total_conflicts"],
        0
    );
    assert_eq!(resolve_json["remaining_repo_conflicts"]["files"], json!([]));
    assert!(std::fs::read_to_string(dir.path().join("src/lib.rs"))
        .unwrap()
        .ends_with('\n'));
}

// =========================================================================
// --include-scope integration tests
// =========================================================================

#[cfg(all(
    feature = "ast-rust",
    feature = "ast-typescript",
    feature = "ast-go",
    feature = "ast-csharp"
))]
const MULTILANG_SCOPE_FIXTURES: &[(&str, &str)] = &[
    (
        "ledger.rs",
        "\
<<<<<<< HEAD
use std::collections::BTreeSet;
=======
use std::collections::HashMap;
>>>>>>> branch

pub fn calculate_fee(amount: i64, expedited: bool) -> i64 {
<<<<<<< HEAD
    amount / 50
=======
    if expedited { amount / 50 + 500 } else { amount / 50 }
>>>>>>> branch
}

impl MergeSession {
    pub fn apply_partial(&mut self) -> Result<(), ()> {
<<<<<<< HEAD
        Ok(())
=======
        Err(())
>>>>>>> branch
    }
}
",
    ),
    (
        "service.ts",
        "\
export class LedgerService {
  public async reconcile(entries: string[]): Promise<number> {
<<<<<<< HEAD
    return entries.length;
=======
    return entries.length + 1;
>>>>>>> branch
  }
}
",
    ),
    (
        "server.go",
        "\
package server

func (s *Server) HandleRequest(id string) error {
<<<<<<< HEAD
	return nil
=======
	return errNotFound
>>>>>>> branch
}
",
    ),
    (
        "Calculator.cs",
        "\
namespace Billing
{
    public class FeeCalculator
    {
        public decimal Compute(decimal amount)
        {
<<<<<<< HEAD
            return amount * 0.02m;
=======
            return amount * 0.03m;
>>>>>>> branch
        }
    }
}
",
    ),
    (
        "notes.md",
        "# Notes\n<<<<<<< HEAD\nleft\n=======\nright\n>>>>>>> branch\n",
    ),
    (
        "broken.rs",
        "<<<<<<< HEAD\nfn broken( { {\n=======\nfn broken2( { {\n>>>>>>> branch\n",
    ),
];

#[cfg(all(
    feature = "ast-rust",
    feature = "ast-typescript",
    feature = "ast-go",
    feature = "ast-csharp"
))]
fn write_multilang_scope_fixtures(dir: &Path) -> Vec<std::path::PathBuf> {
    MULTILANG_SCOPE_FIXTURES
        .iter()
        .map(|(name, body)| {
            let path = dir.join(name);
            std::fs::write(&path, body).unwrap();
            path
        })
        .collect()
}

#[cfg(all(
    feature = "ast-rust",
    feature = "ast-typescript",
    feature = "ast-go",
    feature = "ast-csharp"
))]
#[test]
fn inspect_include_scope_covers_rust_ts_go_csharp_and_unsupported() {
    let dir = tempfile::tempdir().unwrap();
    let paths = write_multilang_scope_fixtures(dir.path());

    let mut cmd = weavr_cmd();
    cmd.args(["inspect", "--include-scope"]);
    for path in &paths {
        cmd.arg(path);
    }
    let out = cmd.output().unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let json: Value = serde_json::from_slice(&out.stdout).expect("valid JSON");
    let files = json["files"].as_array().unwrap();
    assert_eq!(files.len(), 6);

    let rs_hunks = files[0]["hunks"].as_array().unwrap();
    assert!(rs_hunks[0].get("scope").is_none());
    assert_eq!(rs_hunks[1]["scope"]["symbol"], "calculate_fee");
    assert_eq!(
        rs_hunks[1]["scope"]["signature"],
        "pub fn calculate_fee(amount: i64, expedited: bool) -> i64"
    );
    assert_eq!(
        rs_hunks[2]["scope"]["symbol"],
        "impl MergeSession > apply_partial"
    );
    assert_eq!(
        rs_hunks[2]["scope"]["signature"],
        "impl MergeSession > pub fn apply_partial(&mut self) -> Result<(), ()>"
    );

    assert_eq!(
        files[1]["hunks"][0]["scope"]["symbol"],
        "LedgerService > reconcile"
    );
    assert_eq!(
        files[1]["hunks"][0]["scope"]["signature"],
        "export class LedgerService > public async reconcile(entries: string[]): Promise<number>"
    );
    assert_eq!(
        files[2]["hunks"][0]["scope"]["symbol"],
        "(*Server) > HandleRequest"
    );
    assert_eq!(
        files[2]["hunks"][0]["scope"]["signature"],
        "func (s *Server) HandleRequest(id string) error"
    );
    assert_eq!(
        files[3]["hunks"][0]["scope"]["symbol"],
        "Billing > FeeCalculator > Compute"
    );
    assert_eq!(
        files[3]["hunks"][0]["scope"]["signature"],
        "namespace Billing > public class FeeCalculator > public decimal Compute(decimal amount)"
    );
    assert!(files[4]["hunks"][0].get("scope").is_none());
    assert!(files[5]["hunks"][0].get("scope").is_none());
}

#[cfg(feature = "ast-rust")]
#[test]
fn inspect_apply_ast_forwards_include_scope_to_remaining_hunks() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("lib.rs");
    std::fs::write(
        &file,
        "\
<<<<<<< HEAD
use std::collections::BTreeSet;
=======
use std::collections::HashMap;
>>>>>>> branch

pub fn calculate_fee(amount: i64) -> i64 {
<<<<<<< HEAD
    amount / 50
=======
    amount / 25
>>>>>>> branch
}
",
    )
    .unwrap();

    let out = weavr_cmd()
        .args([
            "inspect",
            "--apply-ast",
            "--dry-run",
            "--include-scope",
            file.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let json: Value = serde_json::from_slice(&out.stdout).expect("valid JSON");
    assert_eq!(json["ast_merge"]["results"][0]["hunks_resolved"], 1);
    let remaining_hunks = json["files"][0]["hunks"].as_array().unwrap();
    assert_eq!(remaining_hunks.len(), 1);
    assert_eq!(remaining_hunks[0]["id"], 0);
    assert_eq!(remaining_hunks[0]["scope"]["symbol"], "calculate_fee");
    assert_eq!(
        remaining_hunks[0]["scope"]["signature"],
        "pub fn calculate_fee(amount: i64) -> i64"
    );
}

#[cfg(not(feature = "ast"))]
#[test]
fn inspect_include_scope_omits_scope_without_ast_feature() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("lib.rs");
    std::fs::write(&file, RUST_CONFLICT_A).unwrap();

    let out = weavr_cmd()
        .args(["inspect", "--include-scope", file.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(out.status.success());
    let json: Value = serde_json::from_slice(&out.stdout).expect("valid JSON");
    assert!(json["files"][0]["hunks"][0].get("scope").is_none());
}
