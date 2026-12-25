//! Proposal loading and validation for TUI proposal review mode (`weavr --proposals`).
//!
//! Reuses the versioned multi-file resolution manifest schema from `weavr-core`
//! (`ResolveInput`), checks `expected_hash` per hunk (flagging stale proposals
//! instead of silently applying them), and works in the default binary without
//! requiring the `ai` feature.

use std::collections::HashSet;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};

use weavr_core::{
    AcceptBothOptions, ConflictHunk, HunkId, ManifestHunkResolution, ManifestStrategy,
    MergeSession, Resolution,
};
use weavr_tui::proposal::{Proposal, ProposalState, StaleProposal};

use crate::config::WeavrConfig;
use crate::error::CliError;
use crate::headless::{AiHandle, AstHandle};
use crate::resolve;

/// A file loaded from a proposal manifest together with its merge session and
/// validated per-hunk proposals.
pub struct LoadedProposalFile {
    /// Target file path.
    pub path: PathBuf,
    /// Parsed merge session for the file.
    pub session: MergeSession,
    /// Validated proposals and stale-hash warnings for this file.
    pub proposals: ProposalState,
    /// Original file content when the file has no conflict markers (clean file).
    pub clean_content: Option<String>,
}

/// Loads, validates, and resolves proposals from `manifest_path` (file or `-` for stdin).
///
/// Reading stdin happens completely before TUI initialization. Individual hunk
/// `expected_hash` mismatches are flagged as [`StaleProposal`] entries rather
/// than failing the entire load, so the reviewer sees clear warnings and can
/// resolve stale hunks manually.
#[allow(clippy::too_many_lines)]
pub fn load_proposals(
    manifest_path: &Path,
    cli_files: &[PathBuf],
    config: &WeavrConfig,
) -> Result<Vec<LoadedProposalFile>, CliError> {
    let input = resolve::read_resolutions(manifest_path)?;
    let targets = resolve::resolve_targets(&input, cli_files)?;

    if targets.is_empty() {
        return Err(CliError::NoConflictedFiles);
    }

    let both_options = AcceptBothOptions {
        deduplicate: config.deduplicate,
        ..AcceptBothOptions::default()
    };

    // Phase 1: Read files from disk, deduplicate canonical paths, and parse sessions
    // before initializing optional AST/AI engines (which may perform network I/O).
    let mut seen_canonical: HashSet<PathBuf> = HashSet::with_capacity(targets.len());
    let mut parsed_targets = Vec::with_capacity(targets.len());
    let mut has_conflicted = false;

    for (path, entries) in targets {
        let content = std::fs::read_to_string(&path).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                CliError::FileNotFound(path.clone())
            } else {
                CliError::Io(e)
            }
        })?;

        let canonical = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if !seen_canonical.insert(canonical) {
            return Err(CliError::InvalidArgs(format!(
                "duplicate target file '{}'",
                path.display()
            )));
        }

        let session = MergeSession::from_conflicted(&content, path.clone())?;
        if !session.hunks().is_empty() {
            has_conflicted = true;
        }
        parsed_targets.push((path, content, session, entries));
    }

    // Only build AST/AI handles if at least one conflicted file actually uses those strategies.
    let uses_ast = has_conflicted
        && parsed_targets
            .iter()
            .filter(|(_, _, s, _)| !s.hunks().is_empty())
            .flat_map(|(_, _, _, entries)| entries.iter())
            .any(|e| e.strategy == ManifestStrategy::Ast);
    let uses_ai = has_conflicted
        && parsed_targets
            .iter()
            .filter(|(_, _, s, _)| !s.hunks().is_empty())
            .flat_map(|(_, _, _, entries)| entries.iter())
            .any(|e| e.strategy == ManifestStrategy::Ai);

    // Fail fast before running expensive AST/AI engines (e.g., live AI network calls)
    // when no interactive terminal is available.
    if uses_ast || uses_ai {
        let from_stdin = manifest_path.as_os_str() == "-";
        ensure_interactive_tty(from_stdin)?;
    }

    #[cfg(feature = "ast")]
    let ast_strategy_obj;
    #[cfg(feature = "ast")]
    let ast_handle = if uses_ast {
        if !config.ast.enabled {
            return Err(CliError::InvalidArgs(
                "\"strategy\": \"ast\" requires [ast] enabled=true in config".into(),
            ));
        }
        ast_strategy_obj = crate::tui::build_ast_strategy(&config.ast);
        AstHandle::some(&ast_strategy_obj)
    } else {
        AstHandle::none()
    };
    #[cfg(not(feature = "ast"))]
    let ast_handle = AstHandle::none();
    #[cfg(not(feature = "ast"))]
    let _ = uses_ast;

    #[cfg(feature = "ai")]
    let ai_runtime;
    #[cfg(feature = "ai")]
    let ai_strategy_obj;
    #[cfg(feature = "ai")]
    let ai_handle = if uses_ai {
        if !config.ai.enabled {
            return Err(CliError::InvalidArgs(
                "\"strategy\": \"ai\" requires [ai] enabled=true in config".into(),
            ));
        }
        ai_runtime = tokio::runtime::Runtime::new()
            .map_err(|e| CliError::InvalidArgs(format!("failed to create async runtime: {e}")))?;
        ai_strategy_obj = crate::build_ai_provider(&config.ai)?;
        AiHandle::some(&ai_strategy_obj, &ai_runtime)
    } else {
        AiHandle::none()
    };
    #[cfg(not(feature = "ai"))]
    let ai_handle = AiHandle::none();
    #[cfg(not(feature = "ai"))]
    let _ = uses_ai;

    let mut loaded = Vec::with_capacity(parsed_targets.len());

    for (path, content, session, entries) in parsed_targets {
        if session.hunks().is_empty() {
            if !entries.is_empty() {
                eprintln!(
                    "weavr: warning: {}: file has no conflicts; {} proposal(s) skipped",
                    path.display(),
                    entries.len()
                );
            }
            loaded.push(LoadedProposalFile {
                path,
                session,
                proposals: ProposalState::default(),
                clean_content: Some(content),
            });
            continue;
        }

        let proposals = build_file_proposals(
            &path,
            &session,
            entries,
            &both_options,
            &ast_handle,
            &ai_handle,
        )?;

        loaded.push(LoadedProposalFile {
            path,
            session,
            proposals,
            clean_content: None,
        });
    }

    Ok(loaded)
}

/// Validates and evaluates manifest entries for a single conflicted file into a [`ProposalState`].
fn build_file_proposals(
    path: &Path,
    session: &MergeSession,
    entries: &[ManifestHunkResolution],
    both_options: &AcceptBothOptions,
    ast: &AstHandle<'_>,
    ai: &AiHandle<'_>,
) -> Result<ProposalState, CliError> {
    let hunks = session.hunks();
    let mut state = ProposalState::default();

    for entry in entries {
        let hunk_id = HunkId(entry.hunk_id);
        let Some(hunk) = hunks.iter().find(|h| h.id == hunk_id) else {
            eprintln!(
                "weavr: warning: {}: hunk_id {} does not exist — proposal skipped",
                path.display(),
                entry.hunk_id
            );
            state.skipped_unknown_hunks.push(entry.hunk_id);
            continue;
        };

        // Check expected_hash BEFORE evaluating strategy or storing a ready proposal.
        if let Some(ref expected) = entry.expected_hash {
            if !hunk.matches_hash(expected) {
                let actual = hunk.content_hash_hex();
                eprintln!(
                    "weavr: warning: {}: hunk {} proposal is stale (expected hash {expected}, found {actual}) — skipped",
                    path.display(),
                    entry.hunk_id
                );
                state.stale.insert(
                    hunk_id,
                    StaleProposal {
                        hunk_id,
                        expected_hash: expected.clone(),
                        actual_hash: actual,
                        strategy: entry.strategy,
                        confidence: entry.confidence,
                        rationale: entry.rationale.clone(),
                    },
                );
                continue;
            }
        }

        let Some(mut resolution) =
            evaluate_proposal_strategy(path, hunk, entry, both_options, ast, ai)?
        else {
            continue;
        };

        if entry.confidence.is_some() {
            resolution.metadata.confidence = entry.confidence;
        }
        if resolution.metadata.notes.is_none() {
            resolution.metadata.notes.clone_from(&entry.rationale);
        }

        let confidence = entry.confidence.or(resolution.metadata.confidence);
        let rationale = entry
            .rationale
            .clone()
            .or_else(|| resolution.metadata.notes.clone());

        state.proposals.insert(
            hunk_id,
            Proposal {
                hunk_id,
                resolution,
                strategy: entry.strategy,
                confidence,
                rationale,
            },
        );
    }

    Ok(state)
}

/// Evaluates a single manifest entry's strategy into a `Resolution`.
///
/// Returns `Ok(None)` when an optional engine (AST/AI) declined to merge the
/// hunk so the reviewer can still resolve it manually in the TUI.
fn evaluate_proposal_strategy(
    path: &Path,
    hunk: &ConflictHunk,
    entry: &ManifestHunkResolution,
    both_options: &AcceptBothOptions,
    ast: &AstHandle<'_>,
    ai: &AiHandle<'_>,
) -> Result<Option<Resolution>, CliError> {
    match entry.strategy {
        ManifestStrategy::Left => Ok(Some(Resolution::accept_left(hunk))),
        ManifestStrategy::Right => Ok(Some(Resolution::accept_right(hunk))),
        ManifestStrategy::Both => Ok(Some(Resolution::accept_both(hunk, both_options))),
        ManifestStrategy::Manual => {
            let text = entry.content.as_ref().ok_or_else(|| {
                CliError::InvalidArgs(format!(
                    "hunk_id {}: manual strategy requires \"content\" field",
                    entry.hunk_id
                ))
            })?;
            if contains_conflict_markers(text) {
                return Err(CliError::InvalidArgs(format!(
                    "{}: hunk_id {}: manual proposal content contains conflict markers",
                    path.display(),
                    entry.hunk_id
                )));
            }
            Ok(Some(Resolution::manual(text.clone())))
        }
        ManifestStrategy::Ast => resolve_ast_proposal(path, hunk, entry, ast),
        ManifestStrategy::Ai => resolve_ai_proposal(path, hunk, entry, ai),
    }
}

#[cfg(feature = "ast")]
#[allow(clippy::unnecessary_wraps)] // Matches signature of #[cfg(not(feature = "ast"))] stub
fn resolve_ast_proposal(
    path: &Path,
    hunk: &ConflictHunk,
    entry: &ManifestHunkResolution,
    ast: &AstHandle<'_>,
) -> Result<Option<Resolution>, CliError> {
    match ast.try_resolve(hunk, path) {
        crate::headless::AstAttempt::Resolved(resolution) => Ok(Some(resolution)),
        crate::headless::AstAttempt::Unresolved(reason) => {
            eprintln!(
                "weavr: warning: {}: hunk {} AST proposal skipped ({reason})",
                path.display(),
                entry.hunk_id
            );
            Ok(None)
        }
    }
}

#[cfg(not(feature = "ast"))]
fn resolve_ast_proposal(
    _path: &Path,
    _hunk: &ConflictHunk,
    _entry: &ManifestHunkResolution,
    _ast: &AstHandle<'_>,
) -> Result<Option<Resolution>, CliError> {
    Err(CliError::InvalidArgs(
        "\"strategy\": \"ast\" requires the 'ast' feature (compile with --features ast-all or a language feature such as ast-rust)".into(),
    ))
}

#[cfg(feature = "ai")]
fn resolve_ai_proposal(
    path: &Path,
    hunk: &ConflictHunk,
    entry: &ManifestHunkResolution,
    ai: &AiHandle<'_>,
) -> Result<Option<Resolution>, CliError> {
    match ai.suggest_blocking(hunk) {
        Ok(Some(resolution)) => Ok(Some(resolution)),
        Ok(None) => {
            eprintln!(
                "weavr: warning: {}: hunk {} AI proposal declined (confidence below threshold) — skipped",
                path.display(),
                entry.hunk_id
            );
            Ok(None)
        }
        Err(e) => Err(CliError::Ai(e)),
    }
}

#[cfg(not(feature = "ai"))]
fn resolve_ai_proposal(
    _path: &Path,
    _hunk: &ConflictHunk,
    _entry: &ManifestHunkResolution,
    _ai: &AiHandle<'_>,
) -> Result<Option<Resolution>, CliError> {
    Err(CliError::InvalidArgs(
        "\"strategy\": \"ai\" requires the 'ai' feature (optional legacy direct-API mode; compile with --features ai-claude, ai-openai, or ai-local, or supply agent-generated proposals via \"strategy\": \"manual\")".into(),
    ))
}

/// Returns `true` if `text` contains Git or jj conflict marker lines
/// (matching `weavr_core::MergeSession::validate_resolved_hunks`).
fn contains_conflict_markers(text: &str) -> bool {
    text.lines().any(|line| {
        line.starts_with("<<<<<<<")
            || line.starts_with("=======")
            || line.starts_with(">>>>>>>")
            || is_jj_marker(line)
    })
}

/// Checks whether a line starts with a 7+ character jj conflict marker run.
fn is_jj_marker(line: &str) -> bool {
    let bytes = line.as_bytes();
    let Some(&first) = bytes.first() else {
        return false;
    };
    if first != b'+' && first != b'-' && first != b'%' {
        return false;
    }
    let count = bytes.iter().take_while(|&&b| b == first).count();
    count >= 7 && (count == bytes.len() || bytes.get(count) == Some(&b' '))
}

/// Verifies that an interactive terminal is available before starting the TUI.
///
/// When `--proposals -` reads from piped stdin, stdin has already been consumed
/// to EOF before this check runs. On Unix, `crossterm` automatically opens
/// `/dev/tty` for raw mode and keyboard input when stdin is not a TTY; we probe
/// `/dev/tty` safely (without `unsafe` code) so headless/CI invocations fail
/// fast with an actionable error. On non-Unix platforms, piped stdin is
/// rejected with a clear message advising a file path or `weavr resolve`.
pub fn ensure_interactive_tty(from_stdin: bool) -> Result<(), CliError> {
    if !std::io::stdout().is_terminal() {
        return Err(CliError::InvalidArgs(
            "TUI proposal review requires an interactive terminal on stdout (use `weavr resolve` for non-interactive mode)".into(),
        ));
    }

    if from_stdin {
        #[cfg(unix)]
        {
            std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open("/dev/tty")
                .map_err(|e| {
                    CliError::InvalidArgs(format!(
                        "reading --proposals from stdin requires a controlling terminal (/dev/tty): {e}; use `weavr resolve --resolutions -` for non-interactive mode"
                    ))
                })?;
        }
        #[cfg(not(unix))]
        {
            if !std::io::stdin().is_terminal() {
                return Err(CliError::InvalidArgs(
                    "piping `--proposals -` from stdin in interactive TUI mode requires Unix `/dev/tty`; pass a manifest file path (`weavr --proposals proposals.json`) or use `weavr resolve --resolutions -`".into(),
                ));
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::NamedTempFile;

    fn default_config() -> WeavrConfig {
        WeavrConfig::from_raw(&crate::config::RawConfig::default()).unwrap()
    }

    fn conflict_content() -> &'static str {
        "before\n<<<<<<< HEAD\nfn foo() { 1 }\n=======\nfn foo() { 2 }\n>>>>>>> branch\nafter\n"
    }

    fn write_temp(contents: &str) -> NamedTempFile {
        let mut f = NamedTempFile::new().unwrap();
        write!(f, "{contents}").unwrap();
        f
    }

    #[test]
    fn load_multi_file_proposals_with_valid_and_stale_hashes() {
        let file_a = write_temp(conflict_content());
        let file_b = write_temp(conflict_content());

        let session_a =
            MergeSession::from_conflicted(conflict_content(), file_a.path().to_path_buf()).unwrap();
        let valid_hash = session_a.hunks()[0].content_hash_hex();

        let manifest_json = serde_json::json!({
            "version": 1,
            "files": [
                {
                    "path": file_a.path(),
                    "resolutions": [
                        {
                            "hunk_id": 0,
                            "expected_hash": valid_hash,
                            "strategy": "manual",
                            "content": "fn foo() { 1 + 2 }",
                            "confidence": 92,
                            "rationale": "Combined both branches"
                        }
                    ]
                },
                {
                    "path": file_b.path(),
                    "resolutions": [
                        {
                            "hunk_id": 0,
                            "expected_hash": "deadbeefdeadbeef",
                            "strategy": "right",
                            "confidence": 80,
                            "rationale": "Stale proposal"
                        }
                    ]
                }
            ]
        });
        let manifest_file = write_temp(&manifest_json.to_string());

        let loaded = load_proposals(manifest_file.path(), &[], &default_config()).unwrap();
        assert_eq!(loaded.len(), 2);

        // File A: ready proposal
        assert!(loaded[0].clean_content.is_none());
        let prop_a = loaded[0].proposals.proposal_for(HunkId(0)).unwrap();
        assert_eq!(prop_a.resolution.content, "fn foo() { 1 + 2 }");
        assert_eq!(prop_a.strategy, ManifestStrategy::Manual);
        assert_eq!(prop_a.confidence, Some(92));
        assert_eq!(prop_a.rationale.as_deref(), Some("Combined both branches"));
        assert!(loaded[0].proposals.stale.is_empty());

        // File B: stale proposal flagged, NOT added to ready proposals
        assert!(loaded[1].clean_content.is_none());
        assert!(!loaded[1].proposals.has_proposal_for(HunkId(0)));
        let stale_b = loaded[1].proposals.stale_for(HunkId(0)).unwrap();
        assert_eq!(stale_b.expected_hash, "deadbeefdeadbeef");
        assert_eq!(stale_b.actual_hash, valid_hash);
        assert_eq!(stale_b.rationale.as_deref(), Some("Stale proposal"));
    }

    #[test]
    fn load_single_file_proposals_with_cli_file_arg() {
        let file = write_temp(conflict_content());
        let single_json = serde_json::json!({
            "resolutions": [
                {
                    "hunk_id": 0,
                    "strategy": "left",
                    "confidence": 99,
                    "rationale": "Keep ours"
                }
            ]
        });
        let manifest_file = write_temp(&single_json.to_string());

        let loaded = load_proposals(
            manifest_file.path(),
            &[file.path().to_path_buf()],
            &default_config(),
        )
        .unwrap();
        assert_eq!(loaded.len(), 1);
        let prop = loaded[0].proposals.proposal_for(HunkId(0)).unwrap();
        assert_eq!(prop.resolution.content, "fn foo() { 1 }");
        assert_eq!(prop.confidence, Some(99));
        assert_eq!(prop.rationale.as_deref(), Some("Keep ours"));
    }

    #[test]
    fn load_proposals_skips_unknown_hunk_id_with_warning() {
        let file = write_temp(conflict_content());
        let json = serde_json::json!({
            "version": 1,
            "files": [
                {
                    "path": file.path(),
                    "resolutions": [
                        {"hunk_id": 42, "strategy": "left"}
                    ]
                }
            ]
        });
        let manifest_file = write_temp(&json.to_string());

        let loaded = load_proposals(manifest_file.path(), &[], &default_config()).unwrap();
        assert_eq!(loaded.len(), 1);
        assert!(loaded[0].proposals.proposals.is_empty());
        assert_eq!(loaded[0].proposals.skipped_unknown_hunks, vec![42]);
    }

    #[test]
    fn load_proposals_manual_without_content_errors() {
        let file = write_temp(conflict_content());
        let json = serde_json::json!({
            "version": 1,
            "files": [
                {
                    "path": file.path(),
                    "resolutions": [
                        {"hunk_id": 0, "strategy": "manual"}
                    ]
                }
            ]
        });
        let manifest_file = write_temp(&json.to_string());

        let err = load_proposals(manifest_file.path(), &[], &default_config())
            .err()
            .expect("expected error for manual strategy without content")
            .to_string();
        assert!(err.contains("manual strategy requires"), "{err}");
    }

    #[test]
    fn load_proposals_filters_manifest_by_cli_files() {
        let file_a = write_temp(conflict_content());
        let file_b = write_temp(conflict_content());
        let json = serde_json::json!({
            "version": 1,
            "files": [
                {"path": file_a.path(), "resolutions": [{"hunk_id": 0, "strategy": "left"}]},
                {"path": file_b.path(), "resolutions": [{"hunk_id": 0, "strategy": "right"}]}
            ]
        });
        let manifest_file = write_temp(&json.to_string());

        let loaded = load_proposals(
            manifest_file.path(),
            &[file_b.path().to_path_buf()],
            &default_config(),
        )
        .unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].path, file_b.path());
        assert_eq!(
            loaded[0]
                .proposals
                .proposal_for(HunkId(0))
                .unwrap()
                .strategy,
            ManifestStrategy::Right
        );
    }

    #[test]
    fn load_proposals_marks_clean_file_without_error() {
        let clean = write_temp("fn clean() {}\n");
        let json = serde_json::json!({
            "version": 1,
            "files": [
                {"path": clean.path(), "resolutions": [{"hunk_id": 0, "strategy": "left"}]}
            ]
        });
        let manifest_file = write_temp(&json.to_string());

        let loaded = load_proposals(manifest_file.path(), &[], &default_config()).unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].clean_content.as_deref(), Some("fn clean() {}\n"));
    }

    #[test]
    fn load_proposals_rejects_manual_content_with_conflict_markers() {
        let file = write_temp(conflict_content());
        let json = serde_json::json!({
            "version": 1,
            "files": [
                {
                    "path": file.path(),
                    "resolutions": [
                        {
                            "hunk_id": 0,
                            "strategy": "manual",
                            "content": "<<<<<<< HEAD\nfoo\n=======\nbar\n>>>>>>> branch"
                        }
                    ]
                }
            ]
        });
        let manifest_file = write_temp(&json.to_string());

        let err = load_proposals(manifest_file.path(), &[], &default_config())
            .err()
            .expect("expected conflict marker error")
            .to_string();
        assert!(err.contains("conflict markers"), "{err}");
    }

    #[test]
    fn load_proposals_rejects_manual_content_with_jj_markers() {
        let file = write_temp(conflict_content());
        let json = serde_json::json!({
            "version": 1,
            "files": [
                {
                    "path": file.path(),
                    "resolutions": [
                        {
                            "hunk_id": 0,
                            "strategy": "manual",
                            "content": "+++++++ side 1\nfoo\n"
                        }
                    ]
                }
            ]
        });
        let manifest_file = write_temp(&json.to_string());

        let err = load_proposals(manifest_file.path(), &[], &default_config())
            .err()
            .expect("expected jj marker error")
            .to_string();
        assert!(err.contains("conflict markers"), "{err}");
    }
}
