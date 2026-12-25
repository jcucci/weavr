//! Inspect subcommand — dumps structured conflict data as JSON.

use std::path::{Component, Path, PathBuf};

use weavr_core::{detect_language, MergeSession};

use crate::cli::InspectArgs;
use crate::config::WeavrConfig;
use crate::discovery;
use crate::error::{exit_codes, CliError};
use crate::headless::{AstAttempt, AstHandle};
use crate::output::{
    self, JsonAstPreview, JsonInspectContext, JsonInspectFile, JsonInspectHunk, JsonInspectOutput,
};

/// Builds a deterministic AST merge preview for a single hunk.
fn build_ast_preview(
    hunk: &weavr_core::ConflictHunk,
    path: &Path,
    ast: &AstHandle<'_>,
) -> JsonAstPreview {
    match ast.try_resolve(hunk, path) {
        AstAttempt::Resolved(resolution) => JsonAstPreview {
            available: true,
            content: Some(resolution.content),
            confidence: resolution.metadata.confidence,
            description: resolution.metadata.notes,
            reason: None,
        },
        AstAttempt::Unresolved(reason) => JsonAstPreview {
            available: false,
            content: None,
            confidence: None,
            description: None,
            reason: Some(reason),
        },
    }
}

/// A target file to inspect: `(display_path, read_path)`.
struct InspectTarget {
    /// Path emitted in JSON output (valid relative to CWD).
    display_path: PathBuf,
    /// Concrete filesystem path to read.
    read_path: PathBuf,
}

/// Computes `target` relative to `base` when both share a root prefix.
fn relative_path(target: &Path, base: &Path) -> Option<PathBuf> {
    let target_comps: Vec<Component<'_>> = target.components().collect();
    let base_comps: Vec<Component<'_>> = base.components().collect();

    let common = target_comps
        .iter()
        .zip(base_comps.iter())
        .take_while(|(a, b)| a == b)
        .count();

    if common == 0 {
        return None;
    }

    let mut rel = PathBuf::new();
    for _ in common..base_comps.len() {
        rel.push("..");
    }
    for comp in &target_comps[common..] {
        rel.push(comp.as_os_str());
    }
    Some(rel)
}

/// Resolves the list of files to inspect.
///
/// When auto-discovering via VCS, each file is read from `backend.root().join(rel)`
/// (never probing CWD first, avoiding decoy same-name files) and emitted as a path
/// valid from the current working directory so downstream `weavr resolve` invocations
/// work from any subdirectory.
fn resolve_inspect_targets(args: &InspectArgs) -> Result<Vec<InspectTarget>, CliError> {
    if args.files.is_empty() {
        let backend = discovery::discover_backend(args.vcs)
            .ok_or(CliError::Vcs(weavr_vcs::VcsError::NotInRepo))?;
        let root = backend.root().to_path_buf();
        let files = discovery::discover_conflicted_files(backend.as_ref())?;
        let cwd_canon = std::env::current_dir()
            .ok()
            .and_then(|d| std::fs::canonicalize(d).ok());

        let targets = files
            .into_iter()
            .map(|rel| {
                let read_path = root.join(&rel);
                let display_path = cwd_canon
                    .as_deref()
                    .and_then(|cwd| {
                        let abs = std::fs::canonicalize(&read_path).ok()?;
                        relative_path(&abs, cwd)
                    })
                    .unwrap_or(rel);
                InspectTarget {
                    display_path,
                    read_path,
                }
            })
            .collect();
        Ok(targets)
    } else {
        Ok(args
            .files
            .iter()
            .map(|p| InspectTarget {
                display_path: p.clone(),
                read_path: p.clone(),
            })
            .collect())
    }
}

/// Inspects the resolved files and builds the structured JSON output.
pub(crate) fn inspect_files(
    args: &InspectArgs,
    config: Option<&WeavrConfig>,
) -> Result<JsonInspectOutput, CliError> {
    let targets = resolve_inspect_targets(args)?;

    #[cfg(feature = "ast")]
    let ast_strategy_obj;
    #[cfg(feature = "ast")]
    let ast_handle = if args.include_ast_preview {
        if let Some(cfg) = config {
            if cfg.ast.enabled {
                ast_strategy_obj = crate::tui::build_ast_strategy(&cfg.ast);
                AstHandle::some(&ast_strategy_obj)
            } else {
                AstHandle::disabled()
            }
        } else {
            AstHandle::none()
        }
    } else {
        AstHandle::none()
    };
    #[cfg(not(feature = "ast"))]
    let ast_handle = AstHandle::none();
    #[cfg(not(feature = "ast"))]
    let _ = config;

    let mut files = Vec::with_capacity(targets.len());

    for target in &targets {
        let content = std::fs::read_to_string(&target.read_path).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                CliError::FileNotFound(target.display_path.clone())
            } else {
                CliError::Io(e)
            }
        })?;
        let session = MergeSession::from_conflicted_with_context(
            &content,
            target.display_path.clone(),
            args.context_lines,
        )?;
        let language = detect_language(&target.display_path)
            .display_name()
            .to_string();
        let format = session.format().map(|f| f.as_str().to_string());

        let hunks: Vec<JsonInspectHunk> = session
            .hunks()
            .iter()
            .map(|h| {
                let ast_preview = if args.include_ast_preview {
                    Some(build_ast_preview(h, &target.display_path, &ast_handle))
                } else {
                    None
                };
                JsonInspectHunk {
                    id: h.id.0,
                    content_hash: h.content_hash_hex(),
                    left: h.left.text.clone(),
                    right: h.right.text.clone(),
                    base: h.base.as_ref().map(|b| b.text.clone()),
                    context: JsonInspectContext {
                        before: h.context.before.clone(),
                        after: h.context.after.clone(),
                        start_line_left: h.context.start_line_left,
                        start_line_right: h.context.start_line_right,
                    },
                    ast_preview,
                }
            })
            .collect();

        files.push(JsonInspectFile {
            file: target.display_path.clone(),
            language,
            format,
            hunks,
        });
    }

    Ok(JsonInspectOutput { files })
}

/// Runs the `inspect` subcommand.
pub fn run(args: &InspectArgs, config: Option<&WeavrConfig>) -> Result<i32, CliError> {
    let output_data = inspect_files(args, config)?;
    output::print_json(&output_data)?;
    Ok(exit_codes::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::VcsChoice;
    use std::io::Write;
    use tempfile::NamedTempFile;

    #[cfg(feature = "ast-rust")]
    fn default_config() -> WeavrConfig {
        WeavrConfig::from_raw(&crate::config::RawConfig::default()).unwrap()
    }

    fn inspect_args(files: Vec<PathBuf>) -> InspectArgs {
        InspectArgs {
            files,
            vcs: VcsChoice::Auto,
            context_lines: weavr_core::DEFAULT_CONTEXT_LINES,
            include_ast_preview: false,
        }
    }

    fn conflict_content() -> &'static str {
        "before\n<<<<<<< HEAD\nfn foo() { 1 }\n=======\nfn foo() { 2 }\n>>>>>>> branch\nafter\n"
    }

    fn conflict_content_diff3() -> &'static str {
        "before\n<<<<<<< HEAD\nfn foo() { 1 }\n||||||| base\nfn foo() { 0 }\n=======\nfn foo() { 2 }\n>>>>>>> branch\nafter\n"
    }

    #[test]
    fn inspect_single_file() {
        let mut tmp = NamedTempFile::new().unwrap();
        write!(tmp, "{}", conflict_content()).unwrap();

        let args = inspect_args(vec![tmp.path().to_path_buf()]);
        let code = run(&args, None).unwrap();
        assert_eq!(code, exit_codes::SUCCESS);
    }

    #[test]
    fn inspect_enriches_language_format_and_content_hash() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("lib.rs");
        std::fs::write(&file, conflict_content()).unwrap();

        let args = inspect_args(vec![file]);
        let result = inspect_files(&args, None).unwrap();
        assert_eq!(result.files.len(), 1);
        let f = &result.files[0];
        assert_eq!(f.language, "rust");
        assert_eq!(f.format.as_deref(), Some("git"));
        assert_eq!(f.hunks.len(), 1);
        assert_eq!(f.hunks[0].content_hash.len(), 16);
        assert!(f.hunks[0].ast_preview.is_none());
    }

    #[test]
    fn inspect_respects_context_lines() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("lib.rs");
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
line 10
";
        std::fs::write(&file, content).unwrap();

        let mut args = inspect_args(vec![file]);
        args.context_lines = 5;
        let result = inspect_files(&args, None).unwrap();
        assert_eq!(result.files[0].hunks[0].context.before.len(), 5);
        assert_eq!(result.files[0].hunks[0].context.after.len(), 5);
    }

    #[test]
    fn inspect_detects_jj_formats() {
        let dir = tempfile::tempdir().unwrap();
        let snap = dir.path().join("snap.rs");
        std::fs::write(
            &snap,
            "<<<<<<< Conflict 1 of 1\n+++++++ Side #1\nleft\n------- Base\nbase\n+++++++ Side #2\nright\n>>>>>>> Conflict 1 of 1\n",
        )
        .unwrap();
        let diff = dir.path().join("diff.ts");
        std::fs::write(
            &diff,
            "<<<<<<< Conflict 1 of 1\n+++++++ Side #1\nleft\n%%%%%%% Side #2\n ctx\n-base\n+right\n>>>>>>> Conflict 1 of 1\n",
        )
        .unwrap();

        let result = inspect_files(&inspect_args(vec![snap, diff]), None).unwrap();
        assert_eq!(result.files[0].language, "rust");
        assert_eq!(result.files[0].format.as_deref(), Some("jj_snapshot"));
        assert_eq!(result.files[1].language, "typescript");
        assert_eq!(result.files[1].format.as_deref(), Some("jj_diff"));
    }

    #[test]
    fn inspect_diff3_has_base() {
        let mut tmp = NamedTempFile::new().unwrap();
        write!(tmp, "{}", conflict_content_diff3()).unwrap();

        let result = inspect_files(&inspect_args(vec![tmp.path().to_path_buf()]), None).unwrap();
        let hunks = &result.files[0].hunks;

        assert_eq!(hunks.len(), 1);
        assert_eq!(hunks[0].base.as_deref(), Some("fn foo() { 0 }"));
    }

    #[test]
    fn inspect_multiple_files() {
        let mut tmp1 = NamedTempFile::new().unwrap();
        write!(tmp1, "{}", conflict_content()).unwrap();

        let mut tmp2 = NamedTempFile::new().unwrap();
        write!(tmp2, "{}", conflict_content()).unwrap();

        let args = inspect_args(vec![tmp1.path().to_path_buf(), tmp2.path().to_path_buf()]);
        let code = run(&args, None).unwrap();
        assert_eq!(code, exit_codes::SUCCESS);
    }

    #[test]
    fn inspect_no_conflicts() {
        let mut tmp = NamedTempFile::new().unwrap();
        writeln!(tmp, "fn main() {{}}").unwrap();

        let result = inspect_files(&inspect_args(vec![tmp.path().to_path_buf()]), None).unwrap();
        assert!(result.files[0].hunks.is_empty());
        assert!(result.files[0].format.is_none());
    }

    #[test]
    fn inspect_file_not_found() {
        let args = inspect_args(vec![PathBuf::from("/nonexistent/file.rs")]);
        let result = run(&args, None);
        assert!(result.is_err());
        assert!(matches!(result.unwrap_err(), CliError::FileNotFound(_)));
    }

    #[cfg(feature = "ast-rust")]
    #[test]
    fn inspect_ast_preview_available_for_rust_imports() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("lib.rs");
        let content = "\
<<<<<<< HEAD
use std::collections::HashMap;
use std::io;
=======
use std::collections::HashMap;
use std::path::PathBuf;
>>>>>>> branch
";
        std::fs::write(&file, content).unwrap();

        let mut args = inspect_args(vec![file]);
        args.include_ast_preview = true;
        let result = inspect_files(&args, Some(&default_config())).unwrap();
        let preview = result.files[0].hunks[0]
            .ast_preview
            .as_ref()
            .expect("ast_preview should be populated");
        assert!(preview.available);
        let merged = preview.content.as_deref().unwrap();
        assert!(merged.contains("std::io"));
        assert!(merged.contains("std::path::PathBuf"));
        assert!(preview.confidence.is_some());
        assert!(preview.reason.is_none());
    }

    #[cfg(not(feature = "ast"))]
    #[test]
    fn inspect_ast_preview_reports_unavailable_without_ast_feature() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("lib.rs");
        std::fs::write(&file, conflict_content()).unwrap();

        let mut args = inspect_args(vec![file]);
        args.include_ast_preview = true;
        let result = inspect_files(&args, None).unwrap();
        let preview = result.files[0].hunks[0]
            .ast_preview
            .as_ref()
            .expect("ast_preview should be populated");
        assert!(!preview.available);
        assert!(preview.content.is_none());
        assert!(preview
            .reason
            .as_deref()
            .is_some_and(|r| r.contains("not enabled")));
    }
}
