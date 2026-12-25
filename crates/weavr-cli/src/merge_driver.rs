//! Git merge driver integration.
//!
//! Implements the protocol expected by `git merge-driver`:
//! the driver receives base, ours, and theirs file paths, merges them,
//! writes the result to the ours path, and exits 0 on success.

use std::path::Path;

use crate::cli::{FallbackStrategy, MergeDriverArgs, OutputFormat, Strategy};
use crate::config::WeavrConfig;
use crate::error::{exit_codes, CliError};
use crate::headless;
use crate::output;

/// Context for resolving conflicts in the merge driver.
struct MergeDriverContext<'a> {
    strategy: Strategy,
    deduplicate: bool,
    fallback_strategy: Option<FallbackStrategy>,
    ast: &'a headless::AstHandle<'a>,
    ai: &'a headless::AiHandle<'a>,
}

/// Outcome of resolving conflicts in the merge driver.
struct ResolveOutcome {
    exit_code: i32,
    hunks_resolved: usize,
    unresolved_hunks: Vec<u32>,
    hunk_metadata: Vec<headless::HunkMeta>,
}

/// Runs the merge driver with the given arguments and configuration.
pub fn run(
    args: &MergeDriverArgs,
    config: &WeavrConfig,
    ast: &headless::AstHandle<'_>,
    ai: &headless::AiHandle<'_>,
) -> Result<i32, CliError> {
    let format = args.format;

    if args.log_file.is_some() && format != OutputFormat::Json {
        return Err(CliError::InvalidArgs(
            "--log-file requires --format=json".to_string(),
        ));
    }

    let strategy = resolve_strategy(args.strategy, config);
    let output_path = args.output.as_ref().unwrap_or(&args.ours);
    let file_path = args.path.as_deref().unwrap_or(args.ours.as_path());

    let marker_size = args.marker_size.unwrap_or(7);

    if marker_size != 7 {
        return Err(CliError::MergeDriver(format!(
            "unsupported marker size {marker_size}: weavr currently only supports the default marker size of 7"
        )));
    }

    // Run git merge-file with --diff3 so 3-way base content is preserved for
    // AST/AI structural merges and any partial conflict markers left behind.
    let output = std::process::Command::new("git")
        .args(["merge-file", "--diff3", "--stdout"])
        .arg(&args.ours)
        .arg(&args.base)
        .arg(&args.theirs)
        .output()
        .map_err(|e| CliError::MergeDriver(format!("failed to run git merge-file: {e}")))?;

    let exit_code = output.status.code();

    let merged = String::from_utf8(output.stdout).map_err(|e| {
        CliError::MergeDriver(format!("git merge-file produced invalid UTF-8: {e}"))
    })?;

    let emit_json = |json: &output::JsonMergeDriverOutput| {
        // In JSON output mode, avoid emitting non-JSON text to stderr.
        // Ignore write errors to keep stderr strictly JSON for consumers.
        let _ = output::print_json_stderr(json);
        if let Some(ref log_path) = args.log_file {
            let _ = output::print_json_file(log_path, json);
        }
    };

    let strategy_name = |s: Strategy| match s {
        Strategy::Left => "left",
        Strategy::Right => "right",
        Strategy::Both => "both",
        Strategy::Ast => "ast",
        Strategy::Ai => "ai",
    };

    match exit_code {
        Some(0) => {
            // Clean merge — no conflicts
            std::fs::write(output_path, &merged)?;
            if format == OutputFormat::Json {
                emit_json(&output::JsonMergeDriverOutput {
                    path: file_path.to_path_buf(),
                    hunks_resolved: 0,
                    unresolved_hunks: Vec::new(),
                    clean_merge: true,
                    written: true,
                    strategy: None,
                    hunks: Vec::new(),
                });
            }
            Ok(exit_codes::SUCCESS)
        }
        Some(1..=127) => {
            // Exit code 1..=127 means conflicts remain (git merge-file returns conflict count)
            let ctx = MergeDriverContext {
                strategy,
                deduplicate: config.deduplicate,
                fallback_strategy: args.fallback_strategy,
                ast,
                ai,
            };
            let outcome = resolve_conflicts(&merged, output_path, file_path, &ctx)?;
            if format == OutputFormat::Json {
                emit_json(&output::JsonMergeDriverOutput {
                    path: file_path.to_path_buf(),
                    hunks_resolved: outcome.hunks_resolved,
                    unresolved_hunks: outcome.unresolved_hunks,
                    clean_merge: false,
                    written: true,
                    strategy: Some(strategy_name(strategy).to_string()),
                    hunks: outcome
                        .hunk_metadata
                        .iter()
                        .map(output::JsonHunkResult::from)
                        .collect(),
                });
            }
            Ok(outcome.exit_code)
        }
        other => {
            let stderr = String::from_utf8_lossy(&output.stderr);
            Err(CliError::MergeDriver(format!(
                "git merge-file failed (exit code {}): {}",
                other.map_or("unknown".to_string(), |c| c.to_string()),
                stderr.trim()
            )))
        }
    }
}

/// Determines the strategy to use, in priority order:
/// CLI `--strategy` > `WEAVR_MERGE_STRATEGY` env var > config default
pub(crate) fn resolve_strategy(cli_strategy: Option<Strategy>, config: &WeavrConfig) -> Strategy {
    if let Some(s) = cli_strategy {
        return s;
    }

    if let Ok(env_val) = std::env::var("WEAVR_MERGE_STRATEGY") {
        match env_val.to_lowercase().as_str() {
            "left" => return Strategy::Left,
            "right" => return Strategy::Right,
            "both" => return Strategy::Both,
            "ast" => return Strategy::Ast,
            "ai" => return Strategy::Ai,
            _ => {} // fall through to config default
        }
    }

    config.default_strategy
}

/// Resolves a single hunk according to the merge driver context.
fn resolve_hunk(
    hunk: &weavr_core::ConflictHunk,
    file_path: &Path,
    ctx: &MergeDriverContext<'_>,
    hunk_metadata: &mut Vec<headless::HunkMeta>,
) -> Result<headless::HunkDecision, CliError> {
    match ctx.strategy {
        Strategy::Left => {
            hunk_metadata.push(headless::HunkMeta {
                hunk_id: hunk.id.0,
                strategy: "left".into(),
                provider: None,
                confidence: None,
                explanation: None,
                rationale: None,
                note: None,
            });
            Ok(headless::HunkDecision::Resolved(
                weavr_core::Resolution::accept_left(hunk),
            ))
        }
        Strategy::Right => {
            hunk_metadata.push(headless::HunkMeta {
                hunk_id: hunk.id.0,
                strategy: "right".into(),
                provider: None,
                confidence: None,
                explanation: None,
                rationale: None,
                note: None,
            });
            Ok(headless::HunkDecision::Resolved(
                weavr_core::Resolution::accept_right(hunk),
            ))
        }
        Strategy::Both => {
            hunk_metadata.push(headless::HunkMeta {
                hunk_id: hunk.id.0,
                strategy: "both".into(),
                provider: None,
                confidence: None,
                explanation: None,
                rationale: None,
                note: None,
            });
            let options = weavr_core::AcceptBothOptions {
                order: weavr_core::BothOrder::LeftThenRight,
                deduplicate: ctx.deduplicate,
                trim_whitespace: false,
            };
            Ok(headless::HunkDecision::Resolved(
                weavr_core::Resolution::accept_both(hunk, &options),
            ))
        }
        Strategy::Ast => {
            let ambiguity = match ctx.fallback_strategy {
                Some(fb) => headless::AmbiguityPolicy::Fallback(fb),
                None => headless::AmbiguityPolicy::PreserveMarkers,
            };
            Ok(headless::try_ast_resolve(
                file_path,
                hunk,
                ctx.ast,
                ambiguity,
                ctx.deduplicate,
                hunk_metadata,
            ))
        }
        Strategy::Ai => {
            let ambiguity = headless::AmbiguityPolicy::Fallback(
                ctx.fallback_strategy.unwrap_or(FallbackStrategy::Left),
            );
            headless::try_ai_resolve(hunk, ctx.ai, ambiguity, ctx.deduplicate, hunk_metadata)
        }
    }
}

/// Parses conflicted content, applies the strategy, and writes the result.
fn resolve_conflicts(
    content: &str,
    dest_path: &Path,
    file_path: &Path,
    ctx: &MergeDriverContext<'_>,
) -> Result<ResolveOutcome, CliError> {
    let display_path = file_path.to_path_buf();

    let mut session = weavr_core::MergeSession::from_conflicted(content, display_path)?;
    let hunks: Vec<_> = session.hunks().to_vec();

    if hunks.is_empty() {
        // No conflict markers found — write as-is
        std::fs::write(dest_path, content)?;
        return Ok(ResolveOutcome {
            exit_code: exit_codes::SUCCESS,
            hunks_resolved: 0,
            unresolved_hunks: Vec::new(),
            hunk_metadata: Vec::new(),
        });
    }

    let mut hunk_metadata = Vec::new();

    for hunk in &hunks {
        if let headless::HunkDecision::Resolved(resolution) =
            resolve_hunk(hunk, file_path, ctx, &mut hunk_metadata)?
        {
            session.set_resolution(hunk.id, resolution)?;
        }
    }

    if !session.is_fully_resolved() {
        let unresolved_hunks: Vec<u32> = session.unresolved_hunks().iter().map(|id| id.0).collect();
        let partial = session.apply_partial()?;
        std::fs::write(dest_path, &partial.content)?;
        return Ok(ResolveOutcome {
            exit_code: exit_codes::UNRESOLVED,
            hunks_resolved: partial.summary.resolved_hunks,
            unresolved_hunks,
            hunk_metadata,
        });
    }

    session.apply()?;
    session.validate()?;
    let result = session.complete()?;

    let hunks_resolved = result.summary.resolved_hunks;
    std::fs::write(dest_path, &result.content)?;
    Ok(ResolveOutcome {
        exit_code: exit_codes::SUCCESS,
        hunks_resolved,
        unresolved_hunks: Vec::new(),
        hunk_metadata,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONFLICTED: &str = "\
before
<<<<<<< ours
left content
=======
right content
>>>>>>> theirs
after
";

    fn run_resolve(
        content: &str,
        ours: &Path,
        file_path: &Path,
        strategy: Strategy,
        fallback_strategy: Option<FallbackStrategy>,
        ast: &headless::AstHandle<'_>,
    ) -> Result<ResolveOutcome, CliError> {
        let ai = headless::AiHandle::none();
        let ctx = MergeDriverContext {
            strategy,
            deduplicate: false,
            fallback_strategy,
            ast,
            ai: &ai,
        };
        resolve_conflicts(content, ours, file_path, &ctx)
    }

    #[test]
    fn resolve_conflicts_with_left_strategy() {
        let dir = tempfile::tempdir().unwrap();
        let ours = dir.path().join("ours.txt");
        std::fs::write(&ours, "placeholder").unwrap();

        let outcome = run_resolve(
            CONFLICTED,
            &ours,
            &ours,
            Strategy::Left,
            None,
            &headless::AstHandle::none(),
        )
        .unwrap();

        assert_eq!(outcome.exit_code, 0);
        assert_eq!(outcome.hunks_resolved, 1);
        assert!(outcome.unresolved_hunks.is_empty());
        assert_eq!(outcome.hunk_metadata.len(), 1);
        assert_eq!(outcome.hunk_metadata[0].strategy, "left");
        assert!(outcome.hunk_metadata[0].provider.is_none());
        let result = std::fs::read_to_string(&ours).unwrap();
        assert!(result.contains("left content"));
        assert!(!result.contains("right content"));
        assert!(!result.contains("<<<<<<<"));
    }

    #[test]
    fn resolve_conflicts_with_right_strategy() {
        let dir = tempfile::tempdir().unwrap();
        let ours = dir.path().join("ours.txt");
        std::fs::write(&ours, "placeholder").unwrap();

        let outcome = run_resolve(
            CONFLICTED,
            &ours,
            &ours,
            Strategy::Right,
            None,
            &headless::AstHandle::none(),
        )
        .unwrap();

        assert_eq!(outcome.exit_code, 0);
        assert_eq!(outcome.hunk_metadata.len(), 1);
        assert_eq!(outcome.hunk_metadata[0].strategy, "right");
        let result = std::fs::read_to_string(&ours).unwrap();
        assert!(result.contains("right content"));
        assert!(!result.contains("left content"));
    }

    #[test]
    fn resolve_conflicts_with_both_strategy() {
        let dir = tempfile::tempdir().unwrap();
        let ours = dir.path().join("ours.txt");
        std::fs::write(&ours, "placeholder").unwrap();

        let outcome = run_resolve(
            CONFLICTED,
            &ours,
            &ours,
            Strategy::Both,
            None,
            &headless::AstHandle::none(),
        )
        .unwrap();

        assert_eq!(outcome.exit_code, 0);
        assert_eq!(outcome.hunk_metadata.len(), 1);
        assert_eq!(outcome.hunk_metadata[0].strategy, "both");
        let result = std::fs::read_to_string(&ours).unwrap();
        assert!(result.contains("left content"));
        assert!(result.contains("right content"));
    }

    #[test]
    fn resolve_conflicts_clean_content() {
        let dir = tempfile::tempdir().unwrap();
        let ours = dir.path().join("ours.txt");
        std::fs::write(&ours, "placeholder").unwrap();

        let clean = "no conflicts here\n";
        let outcome = run_resolve(
            clean,
            &ours,
            &ours,
            Strategy::Left,
            None,
            &headless::AstHandle::none(),
        )
        .unwrap();

        assert_eq!(outcome.exit_code, 0);
        assert_eq!(outcome.hunks_resolved, 0);
        assert!(outcome.hunk_metadata.is_empty());
        let result = std::fs::read_to_string(&ours).unwrap();
        assert_eq!(result, clean);
    }

    #[test]
    fn resolve_conflicts_ast_preserves_markers_when_no_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let ours = dir.path().join("ours.txt");
        std::fs::write(&ours, "placeholder").unwrap();

        let outcome = run_resolve(
            CONFLICTED,
            &ours,
            &ours,
            Strategy::Ast,
            None,
            &headless::AstHandle::none(),
        )
        .unwrap();

        assert_eq!(outcome.exit_code, exit_codes::UNRESOLVED);
        assert_eq!(outcome.hunks_resolved, 0);
        assert_eq!(outcome.unresolved_hunks, vec![0]);
        assert_eq!(outcome.hunk_metadata[0].strategy, "unresolved");
        let result = std::fs::read_to_string(&ours).unwrap();
        assert!(result.contains("<<<<<<<"));
        assert!(result.contains("left content"));
        assert!(result.contains("right content"));
    }

    #[test]
    fn resolve_conflicts_ast_uses_explicit_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let ours = dir.path().join("ours.txt");
        std::fs::write(&ours, "placeholder").unwrap();

        let outcome = run_resolve(
            CONFLICTED,
            &ours,
            &ours,
            Strategy::Ast,
            Some(FallbackStrategy::Right),
            &headless::AstHandle::none(),
        )
        .unwrap();

        assert_eq!(outcome.exit_code, exit_codes::SUCCESS);
        assert_eq!(outcome.hunks_resolved, 1);
        assert!(outcome.unresolved_hunks.is_empty());
        assert_eq!(outcome.hunk_metadata[0].strategy, "right");
        let result = std::fs::read_to_string(&ours).unwrap();
        assert!(result.contains("right content"));
        assert!(!result.contains("<<<<<<<"));
    }

    #[cfg(feature = "ast-rust")]
    #[test]
    fn resolve_conflicts_ast_rust_full_and_partial() {
        let dir = tempfile::tempdir().unwrap();
        let ours = dir.path().join("tmp_ours");
        std::fs::write(&ours, "placeholder").unwrap();

        let ast_strategy = crate::tui::build_ast_strategy(&weavr_ast::AstConfig::default());
        let ast_handle = headless::AstHandle::some(&ast_strategy);

        let mixed = "\
<<<<<<< ours
use std::collections::HashMap;
use std::io;
=======
use std::collections::HashMap;
use std::path::PathBuf;
>>>>>>> theirs

<<<<<<< ours
fn greet() -> &'static str { \"hello\" }
=======
fn greet() -> &'static str { \"world\" }
>>>>>>> theirs
";

        // Pass `.rs` via file_path (%P) even though dest_path has no extension
        let outcome = run_resolve(
            mixed,
            &ours,
            Path::new("src/lib.rs"),
            Strategy::Ast,
            None,
            &ast_handle,
        )
        .unwrap();

        assert_eq!(outcome.exit_code, exit_codes::UNRESOLVED);
        assert_eq!(outcome.hunks_resolved, 1);
        assert_eq!(outcome.unresolved_hunks, vec![1]);
        assert_eq!(outcome.hunk_metadata[0].strategy, "ast_merged");
        assert_eq!(outcome.hunk_metadata[1].strategy, "unresolved");

        let result = std::fs::read_to_string(&ours).unwrap();
        assert!(result.contains("std::io"));
        assert!(result.contains("std::path::PathBuf"));
        assert!(result.contains("<<<<<<< ours"));
        assert!(result.contains("\"hello\""));
        assert!(result.contains("\"world\""));
    }

    #[test]
    fn resolve_strategy_cli_wins() {
        let config = test_config(Strategy::Right);
        let result = resolve_strategy(Some(Strategy::Left), &config);
        assert_eq!(result, Strategy::Left);
    }

    #[test]
    fn resolve_strategy_falls_back_to_config() {
        let config = test_config(Strategy::Right);
        // Clear env to avoid interference
        std::env::remove_var("WEAVR_MERGE_STRATEGY");
        let result = resolve_strategy(None, &config);
        assert_eq!(result, Strategy::Right);
    }

    #[cfg(feature = "ai")]
    #[test]
    fn resolve_conflicts_ai_without_provider_falls_back() {
        let dir = tempfile::tempdir().unwrap();
        let ours = dir.path().join("ours.txt");
        std::fs::write(&ours, "placeholder").unwrap();

        let outcome = run_resolve(
            CONFLICTED,
            &ours,
            &ours,
            Strategy::Ai,
            Some(FallbackStrategy::Left),
            &headless::AstHandle::none(),
        )
        .unwrap();

        assert_eq!(outcome.exit_code, 0);
        assert_eq!(outcome.hunks_resolved, 1);
        assert_eq!(outcome.hunk_metadata.len(), 1);
        assert!(outcome.hunk_metadata[0].note.is_some());
        let result = std::fs::read_to_string(&ours).unwrap();
        assert!(result.contains("left content"));
        assert!(!result.contains("right content"));
    }

    #[cfg(not(feature = "ai"))]
    #[test]
    fn resolve_conflicts_ai_without_feature_errors() {
        let dir = tempfile::tempdir().unwrap();
        let ours = dir.path().join("ours.txt");
        std::fs::write(&ours, "placeholder").unwrap();

        let result = run_resolve(
            CONFLICTED,
            &ours,
            &ours,
            Strategy::Ai,
            Some(FallbackStrategy::Left),
            &headless::AstHandle::none(),
        );

        assert!(result.is_err());
    }

    #[test]
    fn json_merge_driver_output_strategy_field_present() {
        let output = output::JsonMergeDriverOutput {
            path: std::path::PathBuf::from("test.rs"),
            hunks_resolved: 1,
            unresolved_hunks: vec![],
            clean_merge: false,
            written: true,
            strategy: Some("left".to_string()),
            hunks: vec![],
        };
        let json = serde_json::to_value(&output).unwrap();
        assert_eq!(json["strategy"], "left");
        assert_eq!(json["unresolved_hunks"], serde_json::json!([]));
    }

    #[test]
    fn json_merge_driver_output_strategy_omitted_for_clean() {
        let output = output::JsonMergeDriverOutput {
            path: std::path::PathBuf::from("test.rs"),
            hunks_resolved: 0,
            unresolved_hunks: vec![],
            clean_merge: true,
            written: true,
            strategy: None,
            hunks: vec![],
        };
        let json = serde_json::to_value(&output).unwrap();
        assert!(json.get("strategy").is_none());
    }

    #[test]
    fn log_file_without_json_format_is_rejected() {
        let args = MergeDriverArgs {
            base: std::path::PathBuf::from("base"),
            ours: std::path::PathBuf::from("ours"),
            theirs: std::path::PathBuf::from("theirs"),
            marker_size: None,
            path: None,
            strategy: None,
            output: None,
            fallback_strategy: None,
            format: crate::cli::OutputFormat::Text,
            log_file: Some(std::path::PathBuf::from("/tmp/weavr.log")),
        };
        let config = test_config(Strategy::Left);
        let result = run(
            &args,
            &config,
            &headless::AstHandle::none(),
            &headless::AiHandle::none(),
        );
        assert!(result.is_err());
        let err = result.unwrap_err().to_string();
        assert!(err.contains("--log-file requires --format=json"));
    }

    fn test_config(strategy: Strategy) -> WeavrConfig {
        WeavrConfig::from_raw(&crate::config::RawConfig {
            strategies: Some(crate::config::RawStrategiesConfig {
                default: Some(
                    match strategy {
                        Strategy::Left => "left",
                        Strategy::Right => "right",
                        Strategy::Both => "both",
                        Strategy::Ast => "ast",
                        Strategy::Ai => "ai",
                    }
                    .into(),
                ),
                deduplicate: None,
            }),
            ..crate::config::RawConfig::default()
        })
        .unwrap()
    }
}
