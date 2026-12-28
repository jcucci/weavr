//! Inspect subcommand — dumps structured conflict data as JSON.

use std::path::Path;

use weavr_core::{detect_language, MergeSession};

use crate::cli::InspectArgs;
use crate::config::WeavrConfig;
use crate::discovery::{self, ResolvedTarget};
use crate::error::{exit_codes, CliError};
use crate::headless::{AstAttempt, AstHandle};
use crate::output::{
    self, JsonAstPreview, JsonEnclosingScope, JsonInspectContext, JsonInspectFile, JsonInspectHunk,
    JsonInspectOutput,
};
use crate::service::{self, AstMergeOptions, HeadlessOutcome, RemainingInspectOptions};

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

/// Computes enclosing scopes for all hunks in `session` when `include_scope` is enabled.
fn compute_hunk_scopes(
    session: &MergeSession,
    language: weavr_core::Language,
    include_scope: bool,
) -> Vec<Option<JsonEnclosingScope>> {
    #[cfg(feature = "ast")]
    {
        if include_scope {
            weavr_ast::resolve_hunk_scopes(session, language)
                .into_iter()
                .map(|s| s.map(JsonEnclosingScope::from))
                .collect()
        } else {
            (0..session.hunks().len()).map(|_| None).collect()
        }
    }
    #[cfg(not(feature = "ast"))]
    {
        let _ = (language, include_scope);
        (0..session.hunks().len()).map(|_| None).collect()
    }
}

/// Parses raw file content into a structured [`JsonInspectFile`].
fn inspect_content(
    content: &str,
    display_path: &Path,
    context_lines: usize,
    include_ast_preview: bool,
    include_scope: bool,
    ast_handle: &AstHandle<'_>,
) -> Result<JsonInspectFile, CliError> {
    let session = MergeSession::from_conflicted_with_context(
        content,
        display_path.to_path_buf(),
        context_lines,
    )?;
    let detected_language = detect_language(display_path);
    let language = detected_language.display_name().to_string();
    let format = session.format().map(|f| f.as_str().to_string());
    let scopes = compute_hunk_scopes(&session, detected_language, include_scope);

    let hunks: Vec<JsonInspectHunk> = session
        .hunks()
        .iter()
        .zip(scopes)
        .map(|(h, scope)| {
            let ast_preview = if include_ast_preview {
                Some(build_ast_preview(h, display_path, ast_handle))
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
                scope,
            }
        })
        .collect();

    Ok(JsonInspectFile {
        file: display_path.to_path_buf(),
        language,
        format,
        hunks,
    })
}

/// Reads a target file from disk, mapping `NotFound` to [`CliError::FileNotFound`].
fn read_target_content(target: &ResolvedTarget) -> Result<String, CliError> {
    std::fs::read_to_string(&target.read_path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            CliError::FileNotFound(target.display_path.clone())
        } else {
            CliError::Io(e)
        }
    })
}

/// Invokes `f` with an [`AstHandle`] configured for optional AST preview generation.
fn with_ast_preview_handle<T>(
    include_ast_preview: bool,
    config: Option<&WeavrConfig>,
    f: impl FnOnce(&AstHandle<'_>) -> Result<T, CliError>,
) -> Result<T, CliError> {
    #[cfg(feature = "ast")]
    {
        let ast_strategy_obj;
        let ast_handle = if include_ast_preview {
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
        f(&ast_handle)
    }
    #[cfg(not(feature = "ast"))]
    {
        let _ = (include_ast_preview, config);
        f(&AstHandle::none())
    }
}

/// Re-parses remaining conflicted files after a headless partial pass, emitting
/// freshly re-indexed hunk IDs, `content_hash`es, and context lines.
///
/// When `dry_run` is `false`, each remaining file is read from disk so returned
/// hashes and hunk IDs are guaranteed to match the post-AST on-disk state. When
/// `dry_run` is `true`, each remaining file is parsed from its simulated
/// in-memory post-AST output.
pub(crate) fn inspect_remaining_after_headless(
    targets: &[ResolvedTarget],
    outcome: &HeadlessOutcome,
    dry_run: bool,
    options: RemainingInspectOptions,
    config: Option<&WeavrConfig>,
) -> Result<Vec<JsonInspectFile>, CliError> {
    with_ast_preview_handle(options.include_ast_preview, config, |ast_handle| {
        let mut remaining = Vec::new();
        for (target, result) in targets.iter().zip(outcome.files.iter()) {
            if !result.is_partial() {
                continue;
            }
            let inspected = if dry_run {
                inspect_content(
                    &result.output,
                    &target.display_path,
                    options.context_lines,
                    options.include_ast_preview,
                    options.include_scope,
                    ast_handle,
                )?
            } else {
                let disk_content = read_target_content(target)?;
                inspect_content(
                    &disk_content,
                    &target.display_path,
                    options.context_lines,
                    options.include_ast_preview,
                    options.include_scope,
                    ast_handle,
                )?
            };

            if !inspected.hunks.is_empty() {
                remaining.push(inspected);
            }
        }

        Ok(remaining)
    })
}

/// Inspects the resolved files and builds the structured JSON output.
pub(crate) fn inspect_files(
    args: &InspectArgs,
    config: Option<&WeavrConfig>,
) -> Result<JsonInspectOutput, CliError> {
    let targets = discovery::resolve_target_paths(&args.files, args.vcs)?;

    let files = with_ast_preview_handle(args.include_ast_preview, config, |ast_handle| {
        let mut files = Vec::with_capacity(targets.len());
        for target in &targets {
            let content = read_target_content(target)?;
            files.push(inspect_content(
                &content,
                &target.display_path,
                args.context_lines,
                args.include_ast_preview,
                args.include_scope,
                ast_handle,
            )?);
        }
        Ok(files)
    })?;

    Ok(JsonInspectOutput {
        ast_merge: None,
        files,
    })
}

/// Runs the `inspect` subcommand.
pub fn run(args: &InspectArgs, config: Option<&WeavrConfig>) -> Result<i32, CliError> {
    if args.apply_ast {
        let fallback_cfg;
        let cfg = if let Some(c) = config {
            c
        } else {
            fallback_cfg = WeavrConfig::from_raw(&crate::config::RawConfig::default())?;
            &fallback_cfg
        };
        let outcome = service::ast_merge_and_inspect(
            &AstMergeOptions {
                files: &args.files,
                vcs: args.vcs,
                dry_run: args.dry_run,
                partial: true,
                auto_stage: args.auto_stage && !args.no_stage,
                inspect_remaining: Some(RemainingInspectOptions {
                    context_lines: args.context_lines,
                    include_ast_preview: args.include_ast_preview,
                    include_scope: args.include_scope,
                }),
            },
            cfg,
        )?;
        for warning in &outcome.headless.warnings {
            eprintln!("{warning}");
        }
        let output_data = JsonInspectOutput {
            ast_merge: Some(outcome.headless.json),
            files: outcome.remaining_files.unwrap_or_default(),
        };
        output::print_json(&output_data)?;
        return Ok(exit_codes::SUCCESS);
    }

    let output_data = inspect_files(args, config)?;
    output::print_json(&output_data)?;
    Ok(exit_codes::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::VcsChoice;
    use std::io::Write;
    use std::path::PathBuf;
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
            include_scope: false,
            apply_ast: false,
            dry_run: false,
            auto_stage: false,
            no_stage: false,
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

    #[cfg(feature = "ast-rust")]
    #[test]
    fn inspect_include_scope_emits_enclosing_symbol_for_rust() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("lib.rs");
        let content = "\
impl MergeSession {
    pub fn apply_partial(&mut self) -> i32 {
<<<<<<< HEAD
        1
=======
        2
>>>>>>> branch
    }
}
";
        std::fs::write(&file, content).unwrap();

        // Omitted when include_scope is false
        let res_without = inspect_files(&inspect_args(vec![file.clone()]), None).unwrap();
        assert!(res_without.files[0].hunks[0].scope.is_none());

        // Populated when include_scope is true
        let mut args = inspect_args(vec![file]);
        args.include_scope = true;
        let res_with = inspect_files(&args, None).unwrap();
        let scope = res_with.files[0].hunks[0]
            .scope
            .as_ref()
            .expect("scope should be populated");
        assert_eq!(scope.symbol, "impl MergeSession > apply_partial");
        assert_eq!(
            scope.signature,
            "impl MergeSession > pub fn apply_partial(&mut self) -> i32"
        );
        assert_eq!(scope.start_line, 2);
        assert_eq!(scope.end_line, 8);
    }

    #[test]
    fn inspect_include_scope_gracefully_omits_unsupported_language() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("notes.md");
        std::fs::write(&file, conflict_content()).unwrap();

        let mut args = inspect_args(vec![file]);
        args.include_scope = true;
        let res = inspect_files(&args, None).unwrap();
        assert!(res.files[0].hunks[0].scope.is_none());
    }
}
