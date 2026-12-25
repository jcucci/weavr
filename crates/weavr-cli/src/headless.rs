//! Headless mode implementation.

use std::path::{Path, PathBuf};

use crate::cli::{FallbackStrategy, Strategy};
use crate::error::CliError;

/// How headless and merge-driver modes handle hunks that a non-total
/// strategy (AST or AI) cannot resolve.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AmbiguityPolicy {
    /// Default fallback (`left`) when no explicit policy was specified.
    /// Used for ambiguous/declined hunks; AI transport errors still propagate.
    DefaultLeft,
    /// Explicit `--fallback-strategy` (`left`, `right`, or `both`).
    /// Also recovers from AI errors.
    Fallback(FallbackStrategy),
    /// Leave unresolved hunks with their original conflict markers (`apply_partial`)
    /// and signal unresolved conflicts via exit code 1.
    PreserveMarkers,
    /// Abort without writing output and return `CliError::AmbiguousHunks`.
    Fail,
}

/// Outcome of attempting AST resolution for a single hunk.
pub(crate) enum AstAttempt {
    /// AST merger produced a structural resolution.
    #[cfg_attr(not(feature = "ast"), allow(dead_code))]
    Resolved(weavr_core::Resolution),
    /// AST could not resolve this hunk (unsupported language, ambiguous structure,
    /// low confidence, disabled, parse error, or feature not compiled).
    Unresolved(String),
}

/// Decision for a single hunk during headless or merge-driver resolution.
pub(crate) enum HunkDecision {
    /// Hunk was resolved (either directly or via fallback).
    Resolved(weavr_core::Resolution),
    /// Hunk was intentionally left unresolved (for partial preservation or failure reporting).
    LeaveUnresolved,
}

/// Metadata for a single hunk resolution, regardless of strategy.
pub struct HunkMeta {
    pub hunk_id: u32,
    pub strategy: String,
    pub provider: Option<String>,
    pub confidence: Option<u8>,
    pub explanation: Option<String>,
    pub rationale: Option<String>,
    pub note: Option<String>,
}

/// Result of headless processing for a single file.
pub struct HeadlessResult {
    /// Display path of the processed file (valid relative to CWD).
    pub path: PathBuf,
    /// Concrete filesystem path to write back to.
    pub write_path: PathBuf,
    /// Total number of conflict hunks in the file.
    pub total_hunks: usize,
    /// Number of hunks that were resolved.
    pub hunks_resolved: usize,
    /// IDs of hunks left unresolved (non-empty only in partial mode).
    pub unresolved_hunks: Vec<u32>,
    /// The merged (or partially merged) output content.
    pub output: String,
    /// Per-hunk resolution metadata.
    pub hunk_metadata: Vec<HunkMeta>,
}

impl HeadlessResult {
    /// Returns `true` if any hunks remain unresolved with preserved conflict markers.
    #[must_use]
    pub fn is_partial(&self) -> bool {
        !self.unresolved_hunks.is_empty()
    }
}

#[cfg(feature = "ast")]
enum AstHandleInner<'a> {
    Enabled(&'a weavr_ast::AstStrategy),
    Disabled,
    None,
}

/// Optional AST strategy handle for headless mode.
///
/// When the `ast` feature is enabled, this wraps an `AstStrategy`, an explicit
/// disabled state (`[ast] enabled = false`), or `None`.
/// When disabled at compile time, it's a zero-size type that always reports AST unavailable.
pub struct AstHandle<'a> {
    #[cfg(feature = "ast")]
    inner: AstHandleInner<'a>,
    #[cfg(not(feature = "ast"))]
    _phantom: std::marker::PhantomData<&'a ()>,
}

impl AstHandle<'_> {
    /// Creates a handle with no AST strategy.
    #[must_use]
    #[allow(dead_code)]
    pub fn none() -> Self {
        Self {
            #[cfg(feature = "ast")]
            inner: AstHandleInner::None,
            #[cfg(not(feature = "ast"))]
            _phantom: std::marker::PhantomData,
        }
    }

    /// Attempts AST resolution for a single hunk using `path` for language detection.
    #[cfg_attr(not(feature = "ast"), allow(clippy::unused_self))]
    pub(crate) fn try_resolve(&self, hunk: &weavr_core::ConflictHunk, path: &Path) -> AstAttempt {
        #[cfg(feature = "ast")]
        {
            match self.inner {
                AstHandleInner::Enabled(strategy) => {
                    let language = weavr_core::detect_language(path);
                    match strategy.try_resolve(hunk, path, language) {
                        Ok(Some(resolution)) => AstAttempt::Resolved(resolution),
                        Ok(None) => AstAttempt::Unresolved(format!(
                            "AST could not structurally merge hunk ({})",
                            language.display_name()
                        )),
                        Err(e) => AstAttempt::Unresolved(format!("AST error: {e}")),
                    }
                }
                AstHandleInner::Disabled => AstAttempt::Unresolved("AST disabled in config".into()),
                AstHandleInner::None => AstAttempt::Unresolved("AST unavailable".into()),
            }
        }
        #[cfg(not(feature = "ast"))]
        {
            let _ = (hunk, path);
            AstAttempt::Unresolved("AST feature not enabled".into())
        }
    }
}

#[cfg(feature = "ast")]
#[allow(clippy::elidable_lifetime_names)]
impl<'a> AstHandle<'a> {
    /// Creates a handle wrapping an enabled AST strategy.
    #[must_use]
    pub fn some(strategy: &'a weavr_ast::AstStrategy) -> Self {
        Self {
            inner: AstHandleInner::Enabled(strategy),
        }
    }

    /// Creates a handle indicating AST is explicitly disabled in config.
    #[must_use]
    pub fn disabled() -> Self {
        Self {
            inner: AstHandleInner::Disabled,
        }
    }
}

/// Optional AI strategy handle for headless mode.
///
/// When the `ai` feature is enabled, this wraps an `Option` containing
/// the AI strategy and a tokio runtime for blocking calls.
/// When disabled, it's a zero-size type.
pub struct AiHandle<'a> {
    #[cfg(feature = "ai")]
    inner: Option<(&'a weavr_ai::AiStrategy, &'a tokio::runtime::Runtime)>,
    #[cfg(not(feature = "ai"))]
    _phantom: std::marker::PhantomData<&'a ()>,
}

impl AiHandle<'_> {
    /// Creates a handle with no AI strategy.
    #[must_use]
    #[allow(dead_code)]
    pub fn none() -> Self {
        Self {
            #[cfg(feature = "ai")]
            inner: None,
            #[cfg(not(feature = "ai"))]
            _phantom: std::marker::PhantomData,
        }
    }
}

#[cfg(feature = "ai")]
#[allow(clippy::elidable_lifetime_names)]
impl<'a> AiHandle<'a> {
    /// Creates a handle wrapping an AI strategy and runtime.
    #[must_use]
    pub fn some(strategy: &'a weavr_ai::AiStrategy, runtime: &'a tokio::runtime::Runtime) -> Self {
        Self {
            inner: Some((strategy, runtime)),
        }
    }

    /// Synchronously calls the AI strategy's suggest method.
    pub fn suggest_blocking(
        &self,
        hunk: &weavr_core::ConflictHunk,
    ) -> Result<Option<weavr_core::Resolution>, weavr_ai::AiError> {
        match self.inner {
            Some((strategy, runtime)) => runtime.block_on(strategy.suggest(hunk)),
            None => Ok(None),
        }
    }

    /// Returns the provider name, if available.
    pub fn provider_name(&self) -> &str {
        match self.inner {
            Some((strategy, _)) => strategy.provider_name(),
            None => "none",
        }
    }
}

/// Runs headless merge on a single file.
#[cfg(test)]
pub fn process_file(
    path: &Path,
    strategy: Strategy,
    dedupe: bool,
    ast: &AstHandle<'_>,
    ai: &AiHandle<'_>,
    ambiguity: AmbiguityPolicy,
) -> Result<HeadlessResult, CliError> {
    process_file_at(path, path, strategy, dedupe, ast, ai, ambiguity)
}

/// Resolves a single hunk under the chosen headless strategy.
#[allow(clippy::too_many_arguments)]
fn resolve_single_hunk(
    display_path: &Path,
    hunk: &weavr_core::ConflictHunk,
    strategy: Strategy,
    dedupe: bool,
    ast: &AstHandle<'_>,
    ai: &AiHandle<'_>,
    ambiguity: AmbiguityPolicy,
    hunk_metadata: &mut Vec<HunkMeta>,
) -> Result<HunkDecision, CliError> {
    match strategy {
        Strategy::Left => {
            hunk_metadata.push(HunkMeta {
                hunk_id: hunk.id.0,
                strategy: "left".into(),
                provider: None,
                confidence: None,
                explanation: None,
                rationale: None,
                note: None,
            });
            Ok(HunkDecision::Resolved(weavr_core::Resolution::accept_left(
                hunk,
            )))
        }
        Strategy::Right => {
            hunk_metadata.push(HunkMeta {
                hunk_id: hunk.id.0,
                strategy: "right".into(),
                provider: None,
                confidence: None,
                explanation: None,
                rationale: None,
                note: None,
            });
            Ok(HunkDecision::Resolved(
                weavr_core::Resolution::accept_right(hunk),
            ))
        }
        Strategy::Both => {
            hunk_metadata.push(HunkMeta {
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
                deduplicate: dedupe,
                trim_whitespace: false,
            };
            Ok(HunkDecision::Resolved(weavr_core::Resolution::accept_both(
                hunk, &options,
            )))
        }
        Strategy::Ast => Ok(try_ast_resolve(
            display_path,
            hunk,
            ast,
            ambiguity,
            dedupe,
            hunk_metadata,
        )),
        Strategy::Ai => try_ai_resolve(hunk, ai, ambiguity, dedupe, hunk_metadata),
    }
}

/// Runs headless merge on a single file read from `read_path` and reported as `display_path`.
pub fn process_file_at(
    read_path: &Path,
    display_path: &Path,
    strategy: Strategy,
    dedupe: bool,
    ast: &AstHandle<'_>,
    ai: &AiHandle<'_>,
    ambiguity: AmbiguityPolicy,
) -> Result<HeadlessResult, CliError> {
    let content = std::fs::read_to_string(read_path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            CliError::FileNotFound(display_path.to_path_buf())
        } else {
            CliError::Io(e)
        }
    })?;
    let mut session =
        weavr_core::MergeSession::from_conflicted(&content, display_path.to_path_buf())?;

    let hunks: Vec<_> = session.hunks().to_vec();
    let total_hunks = hunks.len();

    // Handle files without conflicts (already clean)
    if hunks.is_empty() {
        return Ok(HeadlessResult {
            path: display_path.to_path_buf(),
            write_path: read_path.to_path_buf(),
            total_hunks: 0,
            hunks_resolved: 0,
            unresolved_hunks: Vec::new(),
            output: content,
            hunk_metadata: Vec::new(),
        });
    }

    let mut hunk_metadata = Vec::new();

    for hunk in &hunks {
        let decision = resolve_single_hunk(
            display_path,
            hunk,
            strategy,
            dedupe,
            ast,
            ai,
            ambiguity,
            &mut hunk_metadata,
        )?;
        if let HunkDecision::Resolved(resolution) = decision {
            session.set_resolution(hunk.id, resolution)?;
        }
    }

    if !session.is_fully_resolved() {
        let unresolved: Vec<u32> = session.unresolved_hunks().iter().map(|id| id.0).collect();
        if ambiguity == AmbiguityPolicy::Fail {
            return Err(CliError::AmbiguousHunks(unresolved.len()));
        }
        let partial = session.apply_partial()?;
        return Ok(HeadlessResult {
            path: display_path.to_path_buf(),
            write_path: read_path.to_path_buf(),
            total_hunks,
            hunks_resolved: partial.summary.resolved_hunks,
            unresolved_hunks: unresolved,
            output: partial.content,
            hunk_metadata,
        });
    }

    session.apply()?;
    session.validate()?;
    let result = session.complete()?;

    Ok(HeadlessResult {
        path: display_path.to_path_buf(),
        write_path: read_path.to_path_buf(),
        total_hunks,
        hunks_resolved: result.summary.resolved_hunks,
        unresolved_hunks: Vec::new(),
        output: result.content,
        hunk_metadata,
    })
}

/// Builds a resolution and metadata for a concrete [`FallbackStrategy`].
pub(crate) fn resolve_with_fallback(
    hunk: &weavr_core::ConflictHunk,
    fallback: FallbackStrategy,
    dedupe: bool,
    note: String,
) -> (weavr_core::Resolution, HunkMeta) {
    let (resolution, strategy_name) = match fallback {
        FallbackStrategy::Left => (weavr_core::Resolution::accept_left(hunk), "left"),
        FallbackStrategy::Right => (weavr_core::Resolution::accept_right(hunk), "right"),
        FallbackStrategy::Both => {
            let options = weavr_core::AcceptBothOptions {
                order: weavr_core::BothOrder::LeftThenRight,
                deduplicate: dedupe,
                trim_whitespace: false,
            };
            (weavr_core::Resolution::accept_both(hunk, &options), "both")
        }
    };
    let meta = HunkMeta {
        hunk_id: hunk.id.0,
        strategy: strategy_name.into(),
        provider: None,
        confidence: None,
        explanation: None,
        rationale: None,
        note: Some(note),
    };
    (resolution, meta)
}

/// Applies the configured [`AmbiguityPolicy`] when a primary strategy cannot resolve a hunk.
fn apply_ambiguity_policy(
    hunk: &weavr_core::ConflictHunk,
    ambiguity: AmbiguityPolicy,
    dedupe: bool,
    metadata: &mut Vec<HunkMeta>,
    reason: &str,
) -> HunkDecision {
    match ambiguity {
        AmbiguityPolicy::Fallback(fallback) => {
            let (resolution, meta) =
                resolve_with_fallback(hunk, fallback, dedupe, format!("{reason}, used fallback"));
            metadata.push(meta);
            HunkDecision::Resolved(resolution)
        }
        AmbiguityPolicy::DefaultLeft => {
            let (resolution, meta) = resolve_with_fallback(
                hunk,
                FallbackStrategy::Left,
                dedupe,
                format!("{reason}, used fallback"),
            );
            metadata.push(meta);
            HunkDecision::Resolved(resolution)
        }
        AmbiguityPolicy::PreserveMarkers => {
            metadata.push(HunkMeta {
                hunk_id: hunk.id.0,
                strategy: "unresolved".into(),
                provider: None,
                confidence: None,
                explanation: None,
                rationale: None,
                note: Some(format!("{reason}, preserved markers")),
            });
            HunkDecision::LeaveUnresolved
        }
        AmbiguityPolicy::Fail => HunkDecision::LeaveUnresolved,
    }
}

/// Attempts AST resolution, applying the configured [`AmbiguityPolicy`] when AST cannot resolve.
pub(crate) fn try_ast_resolve(
    path: &Path,
    hunk: &weavr_core::ConflictHunk,
    ast: &AstHandle<'_>,
    ambiguity: AmbiguityPolicy,
    dedupe: bool,
    metadata: &mut Vec<HunkMeta>,
) -> HunkDecision {
    match ast.try_resolve(hunk, path) {
        AstAttempt::Resolved(resolution) => {
            metadata.push(HunkMeta {
                hunk_id: hunk.id.0,
                strategy: "ast_merged".into(),
                provider: None,
                confidence: resolution.metadata.confidence,
                explanation: resolution.metadata.notes.clone(),
                rationale: None,
                note: None,
            });
            HunkDecision::Resolved(resolution)
        }
        AstAttempt::Unresolved(reason) => {
            apply_ambiguity_policy(hunk, ambiguity, dedupe, metadata, &reason)
        }
    }
}

/// Attempts AI resolution with ambiguity policy support.
#[cfg(feature = "ai")]
pub(crate) fn try_ai_resolve(
    hunk: &weavr_core::ConflictHunk,
    ai: &AiHandle<'_>,
    ambiguity: AmbiguityPolicy,
    dedupe: bool,
    metadata: &mut Vec<HunkMeta>,
) -> Result<HunkDecision, CliError> {
    let provider_name = ai.provider_name().to_string();

    match ai.suggest_blocking(hunk) {
        Ok(Some(resolution)) => {
            metadata.push(HunkMeta {
                hunk_id: hunk.id.0,
                strategy: "ai_suggested".into(),
                provider: Some(provider_name),
                confidence: resolution.metadata.confidence,
                explanation: resolution.metadata.notes.clone(),
                rationale: None,
                note: None,
            });
            Ok(HunkDecision::Resolved(resolution))
        }
        Ok(None) => {
            // AI declined (below confidence threshold).
            // Short-circuit immediately under `Fail` so we don't make unnecessary
            // API calls for remaining hunks in the file.
            if ambiguity == AmbiguityPolicy::Fail {
                return Err(CliError::AmbiguousHunks(1));
            }
            Ok(apply_ambiguity_policy(
                hunk,
                ambiguity,
                dedupe,
                metadata,
                "AI declined (below confidence threshold)",
            ))
        }
        Err(e) => {
            // AI errored — recover only when an explicit fallback strategy is set
            if let AmbiguityPolicy::Fallback(fallback) = ambiguity {
                eprintln!("weavr: AI error for hunk {}, falling back: {e}", hunk.id.0);
                let (resolution, meta) = resolve_with_fallback(
                    hunk,
                    fallback,
                    dedupe,
                    format!("AI error: {e}, used fallback"),
                );
                metadata.push(meta);
                Ok(HunkDecision::Resolved(resolution))
            } else {
                Err(CliError::Ai(e))
            }
        }
    }
}

/// Stub when `ai` feature is disabled — returns a clear error.
#[cfg(not(feature = "ai"))]
pub(crate) fn try_ai_resolve(
    _hunk: &weavr_core::ConflictHunk,
    _ai: &AiHandle<'_>,
    _ambiguity: AmbiguityPolicy,
    _dedupe: bool,
    _metadata: &mut Vec<HunkMeta>,
) -> Result<HunkDecision, CliError> {
    Err(CliError::InvalidArgs(
        "--strategy=ai requires the 'ai' feature (optional legacy direct-API mode; compile with --features ai-claude, ai-openai, or ai-local, or use an external coding agent via `weavr inspect` + `weavr resolve` / `--proposals`)".into(),
    ))
}

impl From<&HunkMeta> for crate::output::JsonHunkResult {
    fn from(m: &HunkMeta) -> Self {
        Self {
            hunk_id: m.hunk_id,
            strategy: m.strategy.clone(),
            provider: m.provider.clone(),
            confidence: m.confidence,
            explanation: m.explanation.clone(),
            rationale: m.rationale.clone(),
            note: m.note.clone(),
        }
    }
}

/// Prints a headless result in text format (file writes are already committed).
pub fn print_result(result: &HeadlessResult, dry_run: bool) {
    if dry_run {
        println!("=== {} ===", result.path.display());
        print!("{}", result.output);
    } else if result.is_partial() {
        println!(
            "{}: partially resolved ({}/{} hunks)",
            result.path.display(),
            result.hunks_resolved,
            result.total_hunks
        );
    } else {
        println!(
            "{}: {} hunks resolved",
            result.path.display(),
            result.hunks_resolved
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UNSUPPORTED_CONFLICT: &str = "\
before
<<<<<<< HEAD
left line
=======
right line
>>>>>>> branch
after
";

    #[test]
    fn headless_ast_respects_fallback_strategy() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.txt");
        std::fs::write(&path, UNSUPPORTED_CONFLICT).unwrap();

        let result = process_file(
            &path,
            Strategy::Ast,
            false,
            &AstHandle::none(),
            &AiHandle::none(),
            AmbiguityPolicy::Fallback(FallbackStrategy::Right),
        )
        .unwrap();

        assert!(!result.is_partial());
        assert_eq!(result.hunks_resolved, 1);
        assert!(result.output.contains("right line"));
        assert!(!result.output.contains("left line"));
        assert_eq!(result.hunk_metadata[0].strategy, "right");
        assert!(result.hunk_metadata[0].note.is_some());
    }

    #[test]
    fn headless_ast_respects_fail_on_ambiguous() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.txt");
        std::fs::write(&path, UNSUPPORTED_CONFLICT).unwrap();

        let err = process_file(
            &path,
            Strategy::Ast,
            false,
            &AstHandle::none(),
            &AiHandle::none(),
            AmbiguityPolicy::Fail,
        )
        .err()
        .expect("should fail on ambiguous hunk");

        assert!(matches!(err, CliError::AmbiguousHunks(1)));
    }

    #[test]
    fn headless_ast_partial_preserves_markers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.txt");
        std::fs::write(&path, UNSUPPORTED_CONFLICT).unwrap();

        let result = process_file(
            &path,
            Strategy::Ast,
            false,
            &AstHandle::none(),
            &AiHandle::none(),
            AmbiguityPolicy::PreserveMarkers,
        )
        .unwrap();

        assert!(result.is_partial());
        assert_eq!(result.total_hunks, 1);
        assert_eq!(result.hunks_resolved, 0);
        assert_eq!(result.unresolved_hunks, vec![0]);
        assert!(result.output.contains("<<<<<<< HEAD"));
        assert_eq!(result.hunk_metadata[0].strategy, "unresolved");
    }

    #[cfg(feature = "ast-rust")]
    #[test]
    fn headless_ast_partial_mixed_rust_hunks() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lib.rs");
        let content = "\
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
";
        std::fs::write(&path, content).unwrap();

        let ast_strategy = crate::tui::build_ast_strategy(&weavr_ast::AstConfig::default());
        let ast_handle = AstHandle::some(&ast_strategy);

        let result = process_file(
            &path,
            Strategy::Ast,
            false,
            &ast_handle,
            &AiHandle::none(),
            AmbiguityPolicy::PreserveMarkers,
        )
        .unwrap();

        assert!(result.is_partial());
        assert_eq!(result.total_hunks, 2);
        assert_eq!(result.hunks_resolved, 1);
        assert_eq!(result.unresolved_hunks, vec![1]);
        assert_eq!(result.hunk_metadata[0].strategy, "ast_merged");
        assert_eq!(result.hunk_metadata[1].strategy, "unresolved");
        assert!(result.output.contains("std::io"));
        assert!(result.output.contains("std::path::PathBuf"));
        assert!(result.output.contains("<<<<<<< HEAD"));
    }

    #[cfg(feature = "ast")]
    #[test]
    fn headless_ast_disabled_in_config_reports_disabled_note() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lib.rs");
        std::fs::write(&path, UNSUPPORTED_CONFLICT).unwrap();

        let result = process_file(
            &path,
            Strategy::Ast,
            false,
            &AstHandle::disabled(),
            &AiHandle::none(),
            AmbiguityPolicy::PreserveMarkers,
        )
        .unwrap();

        assert!(result.is_partial());
        assert_eq!(
            result.hunk_metadata[0].note.as_deref(),
            Some("AST disabled in config, preserved markers")
        );
    }
}
