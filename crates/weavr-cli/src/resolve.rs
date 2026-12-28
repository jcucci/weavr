//! Resolve subcommand — applies per-hunk resolutions from a JSON manifest or map.

use std::collections::HashSet;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use weavr_core::{
    AcceptBothOptions, HunkId, ManifestHunkResolution, ManifestStrategy, MergeSession, Resolution,
    ResolveInput,
};

use crate::cli::{OutputFormat, ResolveArgs, VcsChoice};
use crate::config::WeavrConfig;
use crate::discovery;
use crate::error::{exit_codes, CliError};
use crate::headless::{AiHandle, AstHandle, HunkMeta};
use crate::output::{self, JsonHunkResult, JsonResolveFile, JsonResolveOutput};

/// Options controlling programmatic resolution and proposal validation.
#[derive(Debug, Clone, Copy)]
#[allow(clippy::struct_excessive_bools)]
pub(crate) struct ResolveOptions {
    pub dry_run: bool,
    pub fail_on_ambiguous: bool,
    pub dedupe: bool,
    pub auto_stage: bool,
    pub vcs: VcsChoice,
}

impl From<&ResolveArgs> for ResolveOptions {
    fn from(args: &ResolveArgs) -> Self {
        Self {
            dry_run: args.dry_run,
            fail_on_ambiguous: args.fail_on_ambiguous,
            dedupe: args.dedupe,
            auto_stage: args.auto_stage,
            vcs: args.vcs,
        }
    }
}

/// Outcome of applying resolutions across one or more target files.
pub(crate) struct ResolveOutcome {
    pub files: Vec<FileResolveResult>,
    pub json: JsonResolveOutput,
    pub any_unresolved: bool,
    pub staged_paths: Vec<PathBuf>,
    pub warnings: Vec<String>,
}

/// Outcome of validating resolutions and writing a proposals manifest for TUI review.
#[cfg(any(feature = "mcp", test))]
#[derive(Debug, serde::Serialize)]
pub(crate) struct WriteProposalsOutcome {
    pub proposals_path: PathBuf,
    pub proposals_written: bool,
    pub review_command: String,
    pub results: Vec<JsonResolveFile>,
}

/// Reads the resolutions JSON from a file path or stdin (`-`).
pub(crate) fn read_resolutions(path: &Path) -> Result<ResolveInput, CliError> {
    let json_str = if path.as_os_str() == "-" {
        std::io::read_to_string(std::io::stdin())
            .map_err(|e| CliError::InvalidArgs(format!("failed to read stdin: {e}")))?
    } else {
        std::fs::read_to_string(path).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                CliError::FileNotFound(path.to_path_buf())
            } else {
                CliError::Io(e)
            }
        })?
    };

    serde_json::from_str::<ResolveInput>(&json_str)
        .map_err(|e| CliError::InvalidArgs(format!("invalid resolutions JSON: {e}")))
}

/// Checks if two paths refer to the same file (exact equality or canonicalized match).
fn paths_match(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => false,
    }
}

/// Maps the parsed input and optional CLI file arguments into `(path, resolutions)` pairs.
pub(crate) fn resolve_targets<'a>(
    input: &'a ResolveInput,
    cli_files: &[PathBuf],
) -> Result<Vec<(PathBuf, &'a [ManifestHunkResolution])>, CliError> {
    match input {
        ResolveInput::SingleFile(single) => {
            if cli_files.is_empty() {
                return Err(CliError::InvalidArgs(
                    "at least one FILE argument is required when using single-file resolutions format"
                        .into(),
                ));
            }
            Ok(cli_files
                .iter()
                .map(|p| (p.clone(), single.resolutions.as_slice()))
                .collect())
        }
        ResolveInput::Manifest(manifest) => {
            if cli_files.is_empty() {
                Ok(manifest
                    .files
                    .iter()
                    .map(|f| (f.path.clone(), f.resolutions.as_slice()))
                    .collect())
            } else {
                let mut targets = Vec::with_capacity(cli_files.len());
                for cli_path in cli_files {
                    let entry = manifest
                        .files
                        .iter()
                        .find(|f| paths_match(&f.path, cli_path))
                        .ok_or_else(|| {
                            CliError::InvalidArgs(format!(
                                "file '{}' not found in resolution manifest",
                                cli_path.display()
                            ))
                        })?;
                    targets.push((cli_path.clone(), entry.resolutions.as_slice()));
                }
                Ok(targets)
            }
        }
    }
}

/// A parsed and validated file ready for strategy execution.
struct PreparedFile<'a> {
    path: PathBuf,
    session: MergeSession,
    entries: &'a [ManifestHunkResolution],
}

/// Result of resolving a single file in memory (before writing to disk).
pub(crate) struct FileResolveResult {
    pub path: PathBuf,
    pub output_content: String,
    pub total_hunks: usize,
    pub resolved_hunks: usize,
    pub unresolved: Vec<u32>,
    pub is_fully_resolved: bool,
    pub hunk_metadata: Vec<HunkMeta>,
}

/// Reads, parses, and validates a file's hunks, hashes, and entry requirements
/// without executing AST/AI strategies or touching disk.
fn prepare_file(
    path: PathBuf,
    entries: &[ManifestHunkResolution],
    fail_on_ambiguous: bool,
) -> Result<PreparedFile<'_>, CliError> {
    let content = std::fs::read_to_string(&path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            CliError::FileNotFound(path.clone())
        } else {
            CliError::Io(e)
        }
    })?;

    let session = MergeSession::from_conflicted(&content, path.clone())?;
    let hunks = session.hunks();
    let valid_ids: HashSet<u32> = hunks.iter().map(|h| h.id.0).collect();

    for entry in entries {
        let Some(hunk) = hunks.iter().find(|h| h.id.0 == entry.hunk_id) else {
            return Err(CliError::InvalidArgs(format!(
                "hunk_id {} does not exist in {}",
                entry.hunk_id,
                path.display()
            )));
        };

        if let Some(ref expected) = entry.expected_hash {
            if !hunk.matches_hash(expected) {
                return Err(CliError::HashMismatch {
                    path,
                    hunk_id: entry.hunk_id,
                    expected: expected.clone(),
                    actual: hunk.content_hash_hex(),
                });
            }
        }

        if entry.strategy == ManifestStrategy::Manual && entry.content.is_none() {
            return Err(CliError::InvalidArgs(format!(
                "hunk_id {}: manual strategy requires \"content\" field",
                entry.hunk_id
            )));
        }
    }

    if fail_on_ambiguous {
        let covered: HashSet<u32> = entries.iter().map(|e| e.hunk_id).collect();
        let missing_count = valid_ids.iter().filter(|id| !covered.contains(id)).count();
        if missing_count > 0 {
            return Err(CliError::AmbiguousHunks(missing_count));
        }
    }

    Ok(PreparedFile {
        path,
        session,
        entries,
    })
}

/// Result of building resolutions, including per-hunk metadata.
struct BuildResult {
    resolutions: Vec<(HunkId, Resolution)>,
    hunk_metadata: Vec<HunkMeta>,
}

/// Builds `Resolution` objects from validated entries, preserving `confidence` and `rationale`.
fn build_resolutions(
    path: &Path,
    entries: &[ManifestHunkResolution],
    session: &MergeSession,
    both_options: &AcceptBothOptions,
    ast: &AstHandle<'_>,
    ai: &AiHandle<'_>,
) -> Result<BuildResult, CliError> {
    let hunks = session.hunks();
    let mut result = Vec::with_capacity(entries.len());
    let mut hunk_metadata = Vec::with_capacity(entries.len());

    for entry in entries {
        let hunk_id = HunkId(entry.hunk_id);
        let hunk = hunks
            .iter()
            .find(|h| h.id == hunk_id)
            .expect("hunk_id should exist after prepare_file");

        let mut resolution = match entry.strategy {
            ManifestStrategy::Left => Resolution::accept_left(hunk),
            ManifestStrategy::Right => Resolution::accept_right(hunk),
            ManifestStrategy::Both => Resolution::accept_both(hunk, both_options),
            ManifestStrategy::Manual => {
                let text = entry.content.as_ref().ok_or_else(|| {
                    CliError::InvalidArgs(format!(
                        "hunk_id {}: manual strategy requires \"content\" field",
                        entry.hunk_id
                    ))
                })?;
                Resolution::manual(text.clone())
            }
            ManifestStrategy::Ast => resolve_ast_hunk(path, hunk, entry, ast, &mut hunk_metadata)?,
            ManifestStrategy::Ai => resolve_ai_hunk(hunk, entry, ai, &mut hunk_metadata)?,
        };

        // Attach agent-supplied metadata onto the domain Resolution
        // (using the same precedence as HunkMeta: manifest confidence overrides engine)
        if entry.confidence.is_some() {
            resolution.metadata.confidence = entry.confidence;
        }
        if resolution.metadata.notes.is_none() {
            resolution.metadata.notes.clone_from(&entry.rationale);
        }

        // AST and AI strategies push their own metadata inside their helpers
        if !matches!(entry.strategy, ManifestStrategy::Ast | ManifestStrategy::Ai) {
            hunk_metadata.push(HunkMeta {
                hunk_id: entry.hunk_id,
                strategy: entry.strategy.as_str().into(),
                provider: None,
                confidence: entry.confidence,
                explanation: None,
                rationale: entry.rationale.clone(),
                note: None,
            });
        }

        result.push((hunk_id, resolution));
    }
    // Sort metadata by hunk_id for consistent output regardless of input order
    hunk_metadata.sort_by_key(|m| m.hunk_id);
    Ok(BuildResult {
        resolutions: result,
        hunk_metadata,
    })
}

/// Attempts AST resolution for a single hunk in the resolve subcommand.
#[cfg(feature = "ast")]
fn resolve_ast_hunk(
    path: &Path,
    hunk: &weavr_core::ConflictHunk,
    entry: &ManifestHunkResolution,
    ast: &AstHandle<'_>,
    metadata: &mut Vec<HunkMeta>,
) -> Result<Resolution, CliError> {
    match ast.try_resolve(hunk, path) {
        crate::headless::AstAttempt::Resolved(resolution) => {
            metadata.push(HunkMeta {
                hunk_id: entry.hunk_id,
                strategy: "ast_merged".into(),
                provider: None,
                confidence: entry.confidence.or(resolution.metadata.confidence),
                explanation: resolution.metadata.notes.clone(),
                rationale: entry.rationale.clone(),
                note: None,
            });
            Ok(resolution)
        }
        crate::headless::AstAttempt::Unresolved(reason) => Err(CliError::InvalidArgs(format!(
            "hunk_id {}: {reason}",
            entry.hunk_id
        ))),
    }
}

/// Stub when `ast` feature is disabled — returns a clear error.
#[cfg(not(feature = "ast"))]
fn resolve_ast_hunk(
    _path: &Path,
    _hunk: &weavr_core::ConflictHunk,
    _entry: &ManifestHunkResolution,
    _ast: &AstHandle<'_>,
    _metadata: &mut Vec<HunkMeta>,
) -> Result<Resolution, CliError> {
    Err(CliError::InvalidArgs(
        "\"strategy\": \"ast\" requires the 'ast' feature (compile with --features ast-all or a language feature such as ast-rust)".into(),
    ))
}

/// Attempts AI resolution for a single hunk in the resolve subcommand.
#[cfg(feature = "ai")]
fn resolve_ai_hunk(
    hunk: &weavr_core::ConflictHunk,
    entry: &ManifestHunkResolution,
    ai: &AiHandle<'_>,
    metadata: &mut Vec<HunkMeta>,
) -> Result<Resolution, CliError> {
    match ai.suggest_blocking(hunk) {
        Ok(Some(resolution)) => {
            metadata.push(HunkMeta {
                hunk_id: entry.hunk_id,
                strategy: "ai_suggested".into(),
                provider: Some(ai.provider_name().to_string()),
                confidence: entry.confidence.or(resolution.metadata.confidence),
                explanation: resolution.metadata.notes.clone(),
                rationale: entry.rationale.clone(),
                note: None,
            });
            Ok(resolution)
        }
        Ok(None) => Err(CliError::InvalidArgs(format!(
            "hunk_id {}: AI declined resolution (confidence below threshold)",
            entry.hunk_id
        ))),
        Err(e) => Err(CliError::Ai(e)),
    }
}

/// Stub when `ai` feature is disabled — returns a clear error.
#[cfg(not(feature = "ai"))]
fn resolve_ai_hunk(
    _hunk: &weavr_core::ConflictHunk,
    _entry: &ManifestHunkResolution,
    _ai: &AiHandle<'_>,
    _metadata: &mut Vec<HunkMeta>,
) -> Result<Resolution, CliError> {
    Err(CliError::InvalidArgs(
        "\"strategy\": \"ai\" requires the 'ai' feature (optional legacy direct-API mode; compile with --features ai-claude, ai-openai, or ai-local, or supply agent-generated resolutions via \"strategy\": \"manual\")".into(),
    ))
}

/// Executes resolutions for a single already-validated file in memory.
fn execute_prepared(
    prepared: PreparedFile<'_>,
    both_options: &AcceptBothOptions,
    ast: &AstHandle<'_>,
    ai: &AiHandle<'_>,
) -> Result<FileResolveResult, CliError> {
    let PreparedFile {
        path,
        mut session,
        entries,
    } = prepared;

    let total_hunks = session.hunks().len();
    let build_result = build_resolutions(&path, entries, &session, both_options, ast, ai)?;

    for (hunk_id, resolution) in build_result.resolutions {
        session.set_resolution(hunk_id, resolution)?;
    }

    let is_fully_resolved = session.is_fully_resolved();
    let unresolved: Vec<u32> = session.unresolved_hunks().iter().map(|id| id.0).collect();
    let resolved_hunks = total_hunks - unresolved.len();

    let output_content = if total_hunks == 0 {
        session.input().left.content.clone()
    } else if is_fully_resolved {
        let _applied = session.apply()?;
        session.validate()?;
        session.complete()?.content
    } else {
        session.validate_resolved_hunks()?;
        session.apply_partial()?.content
    };

    Ok(FileResolveResult {
        path,
        output_content,
        total_hunks,
        resolved_hunks,
        unresolved,
        is_fully_resolved,
        hunk_metadata: build_result.hunk_metadata,
    })
}

/// Counter for generating unique sibling temporary file names during atomic writes.
static TMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Creates a sibling temporary file in `target`'s parent directory, writes `content`,
/// preserves existing file permissions if available, and returns the temp file path.
fn stage_temp_file(target: &Path, content: &str) -> Result<PathBuf, std::io::Error> {
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let pid = std::process::id();
    let perms = std::fs::metadata(target).ok().map(|m| m.permissions());

    loop {
        let seq = TMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let tmp_path = parent.join(format!(".weavr-tmp-{pid}-{seq}"));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)
        {
            Ok(mut file) => {
                if let Err(e) = file
                    .write_all(content.as_bytes())
                    .and_then(|()| file.flush())
                {
                    drop(file);
                    let _ = std::fs::remove_file(&tmp_path);
                    return Err(e);
                }
                if let Some(p) = perms {
                    let _ = std::fs::set_permissions(&tmp_path, p);
                }
                return Ok(tmp_path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
}

/// Stages all modified files into sibling temp files first (rolling back all temp files
/// if any stage fails), then renames each temp file onto its target path.
pub(crate) fn commit_files_atomically(writes: &[(&Path, &str)]) -> Result<(), std::io::Error> {
    let mut staged: Vec<(PathBuf, &Path)> = Vec::with_capacity(writes.len());

    for &(target, content) in writes {
        match stage_temp_file(target, content) {
            Ok(tmp_path) => staged.push((tmp_path, target)),
            Err(e) => {
                for (tmp, _) in staged {
                    let _ = std::fs::remove_file(tmp);
                }
                return Err(e);
            }
        }
    }

    for (idx, (tmp_path, target)) in staged.iter().enumerate() {
        if let Err(e) = std::fs::rename(tmp_path, target) {
            for (remaining_tmp, _) in &staged[idx..] {
                let _ = std::fs::remove_file(remaining_tmp);
            }
            return Err(e);
        }
    }

    Ok(())
}

/// Validates all targets and executes resolutions in memory without writing to disk.
pub(crate) fn evaluate_resolutions(
    input: &ResolveInput,
    cli_files: &[PathBuf],
    options: ResolveOptions,
    config: &WeavrConfig,
) -> Result<Vec<FileResolveResult>, CliError> {
    let targets = resolve_targets(input, cli_files)?;

    let both_options = AcceptBothOptions {
        deduplicate: options.dedupe,
        ..AcceptBothOptions::default()
    };

    // Check if any targeted resolution uses the AST or AI strategy
    let uses_ast = targets
        .iter()
        .flat_map(|(_, entries)| entries.iter())
        .any(|e| e.strategy == ManifestStrategy::Ast);
    let uses_ai = targets
        .iter()
        .flat_map(|(_, entries)| entries.iter())
        .any(|e| e.strategy == ManifestStrategy::Ai);

    // Build AST handle if needed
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

    // Build AI handle if needed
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
    #[cfg(all(not(feature = "ai"), not(feature = "ast")))]
    let _ = config;

    // Phase 1a: Read, parse, and validate all files, deduplicate physical paths,
    // hunk IDs, and expected_hashes before running any strategies or writing to disk.
    let mut prepared_files = Vec::with_capacity(targets.len());
    let mut seen_canonical: HashSet<PathBuf> = HashSet::with_capacity(targets.len());
    for (path, entries) in targets {
        let prepared = prepare_file(path, entries, options.fail_on_ambiguous)?;
        let canonical =
            std::fs::canonicalize(&prepared.path).unwrap_or_else(|_| prepared.path.clone());
        if !seen_canonical.insert(canonical) {
            return Err(CliError::InvalidArgs(format!(
                "duplicate target file '{}'",
                prepared.path.display()
            )));
        }
        prepared_files.push(prepared);
    }

    // Phase 1b: Execute resolutions and validate outputs for all files in memory.
    let mut resolved_files = Vec::with_capacity(prepared_files.len());
    for prepared in prepared_files {
        resolved_files.push(execute_prepared(
            prepared,
            &both_options,
            &ast_handle,
            &ai_handle,
        )?);
    }

    Ok(resolved_files)
}

/// Evaluates, validates, and (unless `dry_run`) atomically writes resolutions to disk.
pub(crate) fn apply_resolutions(
    input: &ResolveInput,
    cli_files: &[PathBuf],
    options: ResolveOptions,
    config: &WeavrConfig,
) -> Result<ResolveOutcome, CliError> {
    let resolved_files = evaluate_resolutions(input, cli_files, options, config)?;

    // Phase 2: All validations succeeded — commit writes atomically, then stage.
    if !options.dry_run {
        let writes: Vec<(&Path, &str)> = resolved_files
            .iter()
            .filter(|r| r.resolved_hunks > 0)
            .map(|r| (r.path.as_path(), r.output_content.as_str()))
            .collect();
        commit_files_atomically(&writes)?;
    }

    let mut warnings = Vec::new();
    let backend = if options.auto_stage && !options.dry_run {
        let b = discovery::discover_backend(options.vcs);
        if b.is_none() {
            warnings.push("weavr: VCS backend not found, staging disabled".into());
        }
        b
    } else {
        None
    };

    let mut staged_paths = Vec::new();
    let mut json_results = Vec::with_capacity(resolved_files.len());
    let mut any_unresolved = false;

    for result in &resolved_files {
        if !result.is_fully_resolved {
            any_unresolved = true;
        }

        let written = !options.dry_run && result.resolved_hunks > 0;

        if options.auto_stage && written && result.is_fully_resolved {
            if let Some(ref backend) = backend {
                match backend.stage_file(&result.path) {
                    Ok(()) => staged_paths.push(result.path.clone()),
                    Err(e) => {
                        warnings.push(format!("{}: staging failed: {e}", result.path.display()));
                    }
                }
            }
        }

        json_results.push(JsonResolveFile {
            path: result.path.clone(),
            total_hunks: result.total_hunks,
            resolved_hunks: result.resolved_hunks,
            unresolved_hunks: result.unresolved.clone(),
            written,
            hunks: result
                .hunk_metadata
                .iter()
                .map(JsonHunkResult::from)
                .collect(),
        });
    }

    let remaining_repo_conflicts = if options.dry_run {
        None
    } else {
        match crate::service::check_remaining_repo_conflicts(options.vcs) {
            Ok(remaining) => remaining,
            Err(e) => {
                warnings.push(format!("weavr: post-resolve conflict check failed: {e}"));
                None
            }
        }
    };

    Ok(ResolveOutcome {
        files: resolved_files,
        json: JsonResolveOutput {
            results: json_results,
            remaining_repo_conflicts,
        },
        any_unresolved,
        staged_paths,
        warnings,
    })
}

/// Canonicalizes a path that may not yet exist by canonicalizing its parent directory
/// and re-attaching its file name.
#[cfg(any(feature = "mcp", test))]
fn canonical_or_parent_joined(path: &Path) -> Option<PathBuf> {
    if let Ok(canon) = std::fs::canonicalize(path) {
        return Some(canon);
    }
    let file_name = path.file_name()?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let canon_parent = std::fs::canonicalize(parent).ok()?;
    Some(canon_parent.join(file_name))
}

/// Quotes a path for POSIX shell display when it contains spaces or shell metacharacters.
#[cfg(any(feature = "mcp", test))]
fn format_shell_path(path: &Path) -> String {
    let raw = path.display().to_string();
    let is_safe = !raw.is_empty()
        && raw.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(b, b'.' | b'_' | b'/' | b'-' | b':' | b'@' | b'+' | b'=')
        });
    if is_safe {
        raw
    } else {
        format!("'{}'", raw.replace('\'', "'\\''"))
    }
}

/// Validates a multi-file resolution manifest against disk in memory and writes
/// it atomically to `output_path` for TUI review (`weavr --proposals`), without
/// modifying any conflicted source files.
#[cfg(any(feature = "mcp", test))]
pub(crate) fn write_proposals(
    manifest: &weavr_core::ResolutionManifest,
    output_path: &Path,
    options: ResolveOptions,
    config: &WeavrConfig,
) -> Result<WriteProposalsOutcome, CliError> {
    if output_path.as_os_str().is_empty() || output_path.as_os_str() == "-" {
        return Err(CliError::InvalidArgs(
            "proposals_path must be a non-empty file path (not '-')".into(),
        ));
    }

    if options.auto_stage {
        return Err(CliError::InvalidArgs(
            "auto_stage cannot be combined with proposals_path".into(),
        ));
    }

    manifest
        .validate()
        .map_err(|e| CliError::InvalidArgs(e.to_string()))?;

    let input = ResolveInput::Manifest(manifest.clone());
    let eval_options = ResolveOptions {
        dry_run: true,
        auto_stage: false,
        ..options
    };
    let resolved_files = evaluate_resolutions(&input, &[], eval_options, config)?;

    let output_canon = canonical_or_parent_joined(output_path);
    for resolved in &resolved_files {
        let same_path = output_path == resolved.path
            || output_canon
                .as_deref()
                .zip(std::fs::canonicalize(&resolved.path).ok())
                .is_some_and(|(a, b)| a == b);
        if same_path {
            return Err(CliError::InvalidArgs(format!(
                "proposals_path '{}' cannot overwrite conflicted target file '{}'",
                output_path.display(),
                resolved.path.display()
            )));
        }
    }

    let proposals_written = !options.dry_run;
    if proposals_written {
        let mut serialized = serde_json::to_string_pretty(manifest)
            .map_err(|e| CliError::InvalidArgs(format!("failed to serialize proposals: {e}")))?;
        serialized.push('\n');
        commit_files_atomically(&[(output_path, &serialized)])?;
    }

    let results = resolved_files
        .iter()
        .map(|result| JsonResolveFile {
            path: result.path.clone(),
            total_hunks: result.total_hunks,
            resolved_hunks: result.resolved_hunks,
            unresolved_hunks: result.unresolved.clone(),
            written: false,
            hunks: result
                .hunk_metadata
                .iter()
                .map(JsonHunkResult::from)
                .collect(),
        })
        .collect();

    Ok(WriteProposalsOutcome {
        proposals_path: output_path.to_path_buf(),
        proposals_written,
        review_command: format!("weavr --proposals {}", format_shell_path(output_path)),
        results,
    })
}

/// Runs the `resolve` subcommand.
pub fn run(args: &ResolveArgs, config: &WeavrConfig) -> Result<i32, CliError> {
    let input = read_resolutions(&args.resolutions)?;
    let options = ResolveOptions::from(args);
    let outcome = apply_resolutions(&input, &args.files, options, config)?;
    let is_json = args.format == OutputFormat::Json;

    for warning in &outcome.warnings {
        eprintln!("{warning}");
    }

    if is_json {
        output::print_json(&outcome.json)?;
    } else {
        let multiple_files = outcome.files.len() > 1;
        let staged_set: HashSet<&Path> =
            outcome.staged_paths.iter().map(PathBuf::as_path).collect();

        for result in &outcome.files {
            if args.dry_run {
                if multiple_files {
                    println!("=== {} ===", result.path.display());
                }
                print!("{}", result.output_content);
            } else if result.resolved_hunks == 0 {
                println!("{}: unchanged (0 hunks resolved)", result.path.display());
            } else if result.is_fully_resolved {
                println!(
                    "{}: {} hunks resolved",
                    result.path.display(),
                    result.resolved_hunks
                );
            } else {
                println!(
                    "{}: partially resolved ({}/{} hunks)",
                    result.path.display(),
                    result.resolved_hunks,
                    result.total_hunks
                );
            }

            if staged_set.contains(result.path.as_path()) {
                println!("{}: staged", result.path.display());
            }
        }
    }

    Ok(if outcome.any_unresolved && args.fail_on_ambiguous {
        exit_codes::UNRESOLVED
    } else {
        exit_codes::SUCCESS
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::NamedTempFile;

    fn default_config() -> WeavrConfig {
        WeavrConfig::from_raw(&crate::config::RawConfig::default()).unwrap()
    }

    fn conflict_content() -> &'static str {
        "before\n<<<<<<< HEAD\nfn foo() { 1 }\n=======\nfn foo() { 2 }\n>>>>>>> branch\nafter\n"
    }

    fn two_hunk_content() -> &'static str {
        concat!(
            "before\n",
            "<<<<<<< HEAD\nfn foo() { 1 }\n=======\nfn foo() { 2 }\n>>>>>>> branch\n",
            "middle\n",
            "<<<<<<< HEAD\nfn bar() { 3 }\n=======\nfn bar() { 4 }\n>>>>>>> branch\n",
            "after\n"
        )
    }

    fn make_resolutions_json(entries: &str) -> NamedTempFile {
        let mut tmp = NamedTempFile::new().unwrap();
        write!(tmp, "{{\"resolutions\": [{entries}]}}").unwrap();
        tmp
    }

    fn make_raw_json(raw: &str) -> NamedTempFile {
        let mut tmp = NamedTempFile::new().unwrap();
        write!(tmp, "{raw}").unwrap();
        tmp
    }

    #[test]
    fn parse_valid_json_all_strategies() {
        let json = r#"{
            "resolutions": [
                {"hunk_id": 0, "strategy": "left"},
                {"hunk_id": 1, "strategy": "right"},
                {"hunk_id": 2, "strategy": "both"},
                {"hunk_id": 3, "strategy": "manual", "content": "merged"}
            ]
        }"#;
        let ResolveInput::SingleFile(input) = serde_json::from_str(json).unwrap() else {
            panic!("expected SingleFile");
        };
        assert_eq!(input.resolutions.len(), 4);
        assert_eq!(input.resolutions[0].strategy, ManifestStrategy::Left);
        assert_eq!(input.resolutions[1].strategy, ManifestStrategy::Right);
        assert_eq!(input.resolutions[2].strategy, ManifestStrategy::Both);
        assert_eq!(input.resolutions[3].strategy, ManifestStrategy::Manual);
        assert_eq!(input.resolutions[3].content.as_deref(), Some("merged"));
    }

    #[test]
    fn parse_ai_strategy_json() {
        let json = r#"{
            "resolutions": [
                {"hunk_id": 0, "strategy": "ai"}
            ]
        }"#;
        let ResolveInput::SingleFile(input) = serde_json::from_str(json).unwrap() else {
            panic!("expected SingleFile");
        };
        assert_eq!(input.resolutions.len(), 1);
        assert_eq!(input.resolutions[0].strategy, ManifestStrategy::Ai);
    }

    #[test]
    fn manual_without_content_errors() {
        let mut conflict = NamedTempFile::new().unwrap();
        write!(conflict, "{}", conflict_content()).unwrap();

        let resolutions = make_resolutions_json(r#"{"hunk_id": 0, "strategy": "manual"}"#);

        let args = ResolveArgs {
            files: vec![conflict.path().to_path_buf()],
            resolutions: resolutions.path().to_path_buf(),
            dry_run: true,
            fail_on_ambiguous: false,
            dedupe: false,
            auto_stage: false,
            vcs: crate::cli::VcsChoice::Auto,
            format: OutputFormat::Text,
        };
        let result = run(&args, &default_config());
        assert!(result.is_err());
        let err = result.unwrap_err().to_string();
        assert!(err.contains("manual strategy requires"), "{err}");
    }

    #[test]
    fn unknown_hunk_id_errors() {
        let mut conflict = NamedTempFile::new().unwrap();
        write!(conflict, "{}", conflict_content()).unwrap();

        let resolutions = make_resolutions_json(r#"{"hunk_id": 99, "strategy": "left"}"#);

        let args = ResolveArgs {
            files: vec![conflict.path().to_path_buf()],
            resolutions: resolutions.path().to_path_buf(),
            dry_run: true,
            fail_on_ambiguous: false,
            dedupe: false,
            auto_stage: false,
            vcs: crate::cli::VcsChoice::Auto,
            format: OutputFormat::Text,
        };
        let result = run(&args, &default_config());
        assert!(result.is_err());
        let err = result.unwrap_err().to_string();
        assert!(err.contains("hunk_id 99 does not exist"), "{err}");
    }

    #[test]
    fn fail_on_ambiguous_with_missing_hunks() {
        let mut conflict = NamedTempFile::new().unwrap();
        write!(conflict, "{}", two_hunk_content()).unwrap();

        // Only resolve hunk 0, leave hunk 1 uncovered
        let resolutions = make_resolutions_json(r#"{"hunk_id": 0, "strategy": "left"}"#);

        let args = ResolveArgs {
            files: vec![conflict.path().to_path_buf()],
            resolutions: resolutions.path().to_path_buf(),
            dry_run: true,
            fail_on_ambiguous: true,
            dedupe: false,
            auto_stage: false,
            vcs: crate::cli::VcsChoice::Auto,
            format: OutputFormat::Text,
        };
        let result = run(&args, &default_config());
        assert!(result.is_err());
        assert!(matches!(result.unwrap_err(), CliError::AmbiguousHunks(1)));
    }

    #[test]
    fn dry_run_does_not_write_file() {
        let mut conflict = NamedTempFile::new().unwrap();
        write!(conflict, "{}", conflict_content()).unwrap();
        let original = std::fs::read_to_string(conflict.path()).unwrap();

        let resolutions = make_resolutions_json(r#"{"hunk_id": 0, "strategy": "left"}"#);

        let args = ResolveArgs {
            files: vec![conflict.path().to_path_buf()],
            resolutions: resolutions.path().to_path_buf(),
            dry_run: true,
            fail_on_ambiguous: false,
            dedupe: false,
            auto_stage: false,
            vcs: crate::cli::VcsChoice::Auto,
            format: OutputFormat::Text,
        };
        let code = run(&args, &default_config()).unwrap();
        assert_eq!(code, exit_codes::SUCCESS);

        let after = std::fs::read_to_string(conflict.path()).unwrap();
        assert_eq!(original, after, "file should not be modified in dry-run");
    }

    #[test]
    fn resolve_left_writes_file() {
        let mut conflict = NamedTempFile::new().unwrap();
        write!(conflict, "{}", conflict_content()).unwrap();

        let resolutions = make_resolutions_json(r#"{"hunk_id": 0, "strategy": "left"}"#);

        let args = ResolveArgs {
            files: vec![conflict.path().to_path_buf()],
            resolutions: resolutions.path().to_path_buf(),
            dry_run: false,
            fail_on_ambiguous: false,
            dedupe: false,
            auto_stage: false,
            vcs: crate::cli::VcsChoice::Auto,
            format: OutputFormat::Text,
        };
        let code = run(&args, &default_config()).unwrap();
        assert_eq!(code, exit_codes::SUCCESS);

        let result = std::fs::read_to_string(conflict.path()).unwrap();
        assert!(result.contains("fn foo() { 1 }"));
        assert!(!result.contains("<<<<<<<"));
    }

    #[test]
    fn resolve_right_strategy() {
        let mut conflict = NamedTempFile::new().unwrap();
        write!(conflict, "{}", conflict_content()).unwrap();

        let resolutions = make_resolutions_json(r#"{"hunk_id": 0, "strategy": "right"}"#);

        let args = ResolveArgs {
            files: vec![conflict.path().to_path_buf()],
            resolutions: resolutions.path().to_path_buf(),
            dry_run: false,
            fail_on_ambiguous: false,
            dedupe: false,
            auto_stage: false,
            vcs: crate::cli::VcsChoice::Auto,
            format: OutputFormat::Text,
        };
        let code = run(&args, &default_config()).unwrap();
        assert_eq!(code, exit_codes::SUCCESS);

        let result = std::fs::read_to_string(conflict.path()).unwrap();
        assert!(result.contains("fn foo() { 2 }"));
        assert!(!result.contains("<<<<<<<"));
    }

    #[test]
    fn resolve_manual_strategy() {
        let mut conflict = NamedTempFile::new().unwrap();
        write!(conflict, "{}", conflict_content()).unwrap();

        let resolutions = make_resolutions_json(
            r#"{"hunk_id": 0, "strategy": "manual", "content": "fn foo() { merged }"}"#,
        );

        let args = ResolveArgs {
            files: vec![conflict.path().to_path_buf()],
            resolutions: resolutions.path().to_path_buf(),
            dry_run: false,
            fail_on_ambiguous: false,
            dedupe: false,
            auto_stage: false,
            vcs: crate::cli::VcsChoice::Auto,
            format: OutputFormat::Text,
        };
        let code = run(&args, &default_config()).unwrap();
        assert_eq!(code, exit_codes::SUCCESS);

        let result = std::fs::read_to_string(conflict.path()).unwrap();
        assert!(result.contains("fn foo() { merged }"));
    }

    #[test]
    fn resolve_multiple_hunks() {
        let mut conflict = NamedTempFile::new().unwrap();
        write!(conflict, "{}", two_hunk_content()).unwrap();

        let resolutions = make_resolutions_json(
            r#"{"hunk_id": 0, "strategy": "left"}, {"hunk_id": 1, "strategy": "right"}"#,
        );

        let args = ResolveArgs {
            files: vec![conflict.path().to_path_buf()],
            resolutions: resolutions.path().to_path_buf(),
            dry_run: false,
            fail_on_ambiguous: false,
            dedupe: false,
            auto_stage: false,
            vcs: crate::cli::VcsChoice::Auto,
            format: OutputFormat::Text,
        };
        let code = run(&args, &default_config()).unwrap();
        assert_eq!(code, exit_codes::SUCCESS);

        let result = std::fs::read_to_string(conflict.path()).unwrap();
        assert!(result.contains("fn foo() { 1 }"));
        assert!(result.contains("fn bar() { 4 }"));
        assert!(!result.contains("<<<<<<<"));
    }

    #[test]
    fn partial_resolve_without_fail_on_ambiguous() {
        let mut conflict = NamedTempFile::new().unwrap();
        write!(conflict, "{}", two_hunk_content()).unwrap();

        // Only resolve hunk 0
        let resolutions = make_resolutions_json(r#"{"hunk_id": 0, "strategy": "left"}"#);

        let args = ResolveArgs {
            files: vec![conflict.path().to_path_buf()],
            resolutions: resolutions.path().to_path_buf(),
            dry_run: false,
            fail_on_ambiguous: false,
            dedupe: false,
            auto_stage: false,
            vcs: crate::cli::VcsChoice::Auto,
            format: OutputFormat::Text,
        };
        let code = run(&args, &default_config()).unwrap();
        assert_eq!(code, exit_codes::SUCCESS);

        let result = std::fs::read_to_string(conflict.path()).unwrap();
        // Hunk 0 should be resolved
        assert!(result.contains("fn foo() { 1 }"));
        // Hunk 1 should still have conflict markers
        assert!(result.contains("<<<<<<<"));
    }

    #[test]
    fn invalid_json_errors() {
        let mut resolutions = NamedTempFile::new().unwrap();
        write!(resolutions, "not json").unwrap();

        let mut conflict = NamedTempFile::new().unwrap();
        write!(conflict, "{}", conflict_content()).unwrap();

        let args = ResolveArgs {
            files: vec![conflict.path().to_path_buf()],
            resolutions: resolutions.path().to_path_buf(),
            dry_run: true,
            fail_on_ambiguous: false,
            dedupe: false,
            auto_stage: false,
            vcs: crate::cli::VcsChoice::Auto,
            format: OutputFormat::Text,
        };
        let result = run(&args, &default_config());
        assert!(result.is_err());
        let err = result.unwrap_err().to_string();
        assert!(err.contains("invalid resolutions JSON"), "{err}");
    }

    #[test]
    fn resolutions_file_not_found() {
        let mut conflict = NamedTempFile::new().unwrap();
        write!(conflict, "{}", conflict_content()).unwrap();

        let args = ResolveArgs {
            files: vec![conflict.path().to_path_buf()],
            resolutions: PathBuf::from("/nonexistent/resolutions.json"),
            dry_run: true,
            fail_on_ambiguous: false,
            dedupe: false,
            auto_stage: false,
            vcs: crate::cli::VcsChoice::Auto,
            format: OutputFormat::Text,
        };
        let result = run(&args, &default_config());
        assert!(result.is_err());
        assert!(matches!(result.unwrap_err(), CliError::FileNotFound(_)));
    }

    #[test]
    fn json_output_format() {
        let mut conflict = NamedTempFile::new().unwrap();
        write!(conflict, "{}", conflict_content()).unwrap();

        let resolutions = make_resolutions_json(r#"{"hunk_id": 0, "strategy": "left"}"#);

        let args = ResolveArgs {
            files: vec![conflict.path().to_path_buf()],
            resolutions: resolutions.path().to_path_buf(),
            dry_run: true,
            fail_on_ambiguous: false,
            dedupe: false,
            auto_stage: false,
            vcs: crate::cli::VcsChoice::Auto,
            format: OutputFormat::Json,
        };
        let code = run(&args, &default_config()).unwrap();
        assert_eq!(code, exit_codes::SUCCESS);
    }

    #[test]
    fn multiple_files() {
        let mut conflict1 = NamedTempFile::new().unwrap();
        write!(conflict1, "{}", conflict_content()).unwrap();

        let mut conflict2 = NamedTempFile::new().unwrap();
        write!(conflict2, "{}", conflict_content()).unwrap();

        let resolutions = make_resolutions_json(r#"{"hunk_id": 0, "strategy": "left"}"#);

        let args = ResolveArgs {
            files: vec![
                conflict1.path().to_path_buf(),
                conflict2.path().to_path_buf(),
            ],
            resolutions: resolutions.path().to_path_buf(),
            dry_run: false,
            fail_on_ambiguous: false,
            dedupe: false,
            auto_stage: false,
            vcs: crate::cli::VcsChoice::Auto,
            format: OutputFormat::Text,
        };
        let code = run(&args, &default_config()).unwrap();
        assert_eq!(code, exit_codes::SUCCESS);

        for path in [conflict1.path(), conflict2.path()] {
            let result = std::fs::read_to_string(path).unwrap();
            assert!(result.contains("fn foo() { 1 }"));
            assert!(!result.contains("<<<<<<<"));
        }
    }

    #[test]
    fn multi_file_manifest_resolves_independent_files_without_cli_paths() {
        let mut conflict1 = NamedTempFile::new().unwrap();
        write!(conflict1, "{}", conflict_content()).unwrap();

        let mut conflict2 = NamedTempFile::new().unwrap();
        write!(conflict2, "{}", two_hunk_content()).unwrap();

        let manifest_json = serde_json::json!({
            "version": 1,
            "files": [
                {
                    "path": conflict1.path(),
                    "resolutions": [
                        {"hunk_id": 0, "strategy": "left"}
                    ]
                },
                {
                    "path": conflict2.path(),
                    "resolutions": [
                        {"hunk_id": 0, "strategy": "right"},
                        {"hunk_id": 1, "strategy": "manual", "content": "fn bar() { 42 }"}
                    ]
                }
            ]
        });
        let manifest_file = make_raw_json(&manifest_json.to_string());

        let args = ResolveArgs {
            files: vec![],
            resolutions: manifest_file.path().to_path_buf(),
            dry_run: false,
            fail_on_ambiguous: true,
            dedupe: false,
            auto_stage: false,
            vcs: crate::cli::VcsChoice::Auto,
            format: OutputFormat::Text,
        };
        let code = run(&args, &default_config()).unwrap();
        assert_eq!(code, exit_codes::SUCCESS);

        let content1 = std::fs::read_to_string(conflict1.path()).unwrap();
        assert!(content1.contains("fn foo() { 1 }"));
        assert!(!content1.contains("<<<<<<<"));

        let content2 = std::fs::read_to_string(conflict2.path()).unwrap();
        assert!(content2.contains("fn foo() { 2 }"));
        assert!(content2.contains("fn bar() { 42 }"));
        assert!(!content2.contains("<<<<<<<"));
    }

    #[test]
    fn single_file_format_without_cli_files_errors() {
        let resolutions = make_resolutions_json(r#"{"hunk_id": 0, "strategy": "left"}"#);
        let args = ResolveArgs {
            files: vec![],
            resolutions: resolutions.path().to_path_buf(),
            dry_run: true,
            fail_on_ambiguous: false,
            dedupe: false,
            auto_stage: false,
            vcs: crate::cli::VcsChoice::Auto,
            format: OutputFormat::Text,
        };
        let err = run(&args, &default_config()).unwrap_err().to_string();
        assert!(err.contains("at least one FILE argument"), "{err}");
    }

    #[test]
    fn hash_mismatch_rejects_atomically_with_no_partial_writes() {
        let mut conflict1 = NamedTempFile::new().unwrap();
        write!(conflict1, "{}", conflict_content()).unwrap();
        let original1 = std::fs::read_to_string(conflict1.path()).unwrap();

        let mut conflict2 = NamedTempFile::new().unwrap();
        write!(conflict2, "{}", conflict_content()).unwrap();
        let original2 = std::fs::read_to_string(conflict2.path()).unwrap();

        let session1 =
            MergeSession::from_conflicted(&original1, conflict1.path().to_path_buf()).unwrap();
        let valid_hash = session1.hunks()[0].content_hash_hex();

        let manifest_json = serde_json::json!({
            "version": 1,
            "files": [
                {
                    "path": conflict1.path(),
                    "resolutions": [
                        {"hunk_id": 0, "expected_hash": valid_hash, "strategy": "left"}
                    ]
                },
                {
                    "path": conflict2.path(),
                    "resolutions": [
                        {"hunk_id": 0, "expected_hash": "deadbeefdeadbeef", "strategy": "right"}
                    ]
                }
            ]
        });
        let manifest_file = make_raw_json(&manifest_json.to_string());

        let args = ResolveArgs {
            files: vec![],
            resolutions: manifest_file.path().to_path_buf(),
            dry_run: false,
            fail_on_ambiguous: false,
            dedupe: false,
            auto_stage: false,
            vcs: crate::cli::VcsChoice::Auto,
            format: OutputFormat::Text,
        };
        let err = run(&args, &default_config()).unwrap_err();
        assert!(matches!(err, CliError::HashMismatch { hunk_id: 0, .. }));

        // Neither file should have been modified on disk!
        assert_eq!(
            std::fs::read_to_string(conflict1.path()).unwrap(),
            original1
        );
        assert_eq!(
            std::fs::read_to_string(conflict2.path()).unwrap(),
            original2
        );
    }

    #[test]
    fn parse_ast_strategy_json() {
        let json = r#"{
            "resolutions": [
                {"hunk_id": 0, "strategy": "ast"}
            ]
        }"#;
        let ResolveInput::SingleFile(input) = serde_json::from_str(json).unwrap() else {
            panic!("expected SingleFile");
        };
        assert_eq!(input.resolutions.len(), 1);
        assert_eq!(input.resolutions[0].strategy, ManifestStrategy::Ast);
    }

    #[cfg(feature = "ast-rust")]
    #[test]
    fn resolve_ast_strategy_merges_rust_imports() {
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

        let resolutions = make_resolutions_json(r#"{"hunk_id": 0, "strategy": "ast"}"#);

        let args = ResolveArgs {
            files: vec![file.clone()],
            resolutions: resolutions.path().to_path_buf(),
            dry_run: false,
            fail_on_ambiguous: false,
            dedupe: false,
            auto_stage: false,
            vcs: crate::cli::VcsChoice::Auto,
            format: OutputFormat::Text,
        };
        let code = run(&args, &default_config()).unwrap();
        assert_eq!(code, exit_codes::SUCCESS);

        let result = std::fs::read_to_string(&file).unwrap();
        assert!(result.contains("std::io"));
        assert!(result.contains("std::path::PathBuf"));
        assert!(!result.contains("<<<<<<<"));
    }

    #[cfg(feature = "ast")]
    #[test]
    fn resolve_ast_strategy_errors_on_unresolvable_hunk() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("notes.txt");
        std::fs::write(&file, conflict_content()).unwrap();

        let resolutions = make_resolutions_json(r#"{"hunk_id": 0, "strategy": "ast"}"#);

        let args = ResolveArgs {
            files: vec![file],
            resolutions: resolutions.path().to_path_buf(),
            dry_run: true,
            fail_on_ambiguous: false,
            dedupe: false,
            auto_stage: false,
            vcs: crate::cli::VcsChoice::Auto,
            format: OutputFormat::Text,
        };
        let err = run(&args, &default_config()).unwrap_err().to_string();
        assert!(err.contains("hunk_id 0"), "{err}");
    }

    #[cfg(feature = "ast")]
    #[test]
    fn resolve_ast_strategy_errors_when_disabled_in_config() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("lib.rs");
        std::fs::write(&file, conflict_content()).unwrap();

        let resolutions = make_resolutions_json(r#"{"hunk_id": 0, "strategy": "ast"}"#);

        let args = ResolveArgs {
            files: vec![file],
            resolutions: resolutions.path().to_path_buf(),
            dry_run: true,
            fail_on_ambiguous: false,
            dedupe: false,
            auto_stage: false,
            vcs: crate::cli::VcsChoice::Auto,
            format: OutputFormat::Text,
        };
        let mut config = default_config();
        config.ast.enabled = false;
        let err = run(&args, &config).unwrap_err().to_string();
        assert!(err.contains("requires [ast] enabled=true"), "{err}");
    }

    #[cfg(not(feature = "ast"))]
    #[test]
    fn resolve_ast_strategy_without_feature_errors() {
        let mut conflict = NamedTempFile::new().unwrap();
        write!(conflict, "{}", conflict_content()).unwrap();

        let resolutions = make_resolutions_json(r#"{"hunk_id": 0, "strategy": "ast"}"#);

        let args = ResolveArgs {
            files: vec![conflict.path().to_path_buf()],
            resolutions: resolutions.path().to_path_buf(),
            dry_run: true,
            fail_on_ambiguous: false,
            dedupe: false,
            auto_stage: false,
            vcs: crate::cli::VcsChoice::Auto,
            format: OutputFormat::Text,
        };
        let err = run(&args, &default_config()).unwrap_err().to_string();
        assert!(err.contains("requires the 'ast' feature"), "{err}");
    }
}
