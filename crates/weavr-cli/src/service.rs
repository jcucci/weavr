//! Shared programmatic service layer used by both CLI modes and the MCP adapter.
//!
//! All functions in this module are pure of stdout/stderr printing so the CLI
//! and the stdio MCP server share the exact same discovery, checking,
//! inspection, headless/AST merge, resolution, and proposal-writing logic
//! without duplicating business rules.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use weavr_vcs::VcsBackend;

use crate::check::{self, CheckResult};
#[cfg(any(feature = "mcp", test))]
use crate::cli::InspectArgs;
use crate::cli::{Strategy, VcsChoice};
use crate::config::WeavrConfig;
use crate::discovery::{self, ResolvedTarget};
use crate::error::CliError;
use crate::headless::{self, AmbiguityPolicy, HeadlessResult};
use crate::inspect;
#[cfg(any(feature = "mcp", test))]
use crate::output::JsonInspectOutput;
use crate::output::{
    JsonCheckOutput, JsonHeadlessFile, JsonHeadlessOutput, JsonHunkResult, JsonInspectFile,
    JsonListOutput,
};
use crate::resolve;

/// Result of checking one or more files for conflict markers.
pub(crate) struct CheckSummary {
    pub results: Vec<CheckResult>,
}

impl CheckSummary {
    /// Returns `true` if any checked file contains conflict markers.
    #[must_use]
    pub fn has_conflicts(&self) -> bool {
        self.results.iter().any(|r| r.conflict_count > 0)
    }

    /// Converts this summary into the structured JSON output type.
    #[must_use]
    pub fn to_json(&self) -> JsonCheckOutput {
        check::to_json_output(&self.results)
    }
}

/// Discovers conflicted files via the requested VCS backend, emitting paths
/// relative to the current working directory so downstream tools work from any
/// subdirectory.
pub(crate) fn list_conflicts(vcs: VcsChoice) -> Result<JsonListOutput, CliError> {
    let targets = discovery::resolve_target_paths(&[], vcs)?;
    let conflicted_files = targets.into_iter().map(|t| t.display_path).collect();
    Ok(JsonListOutput { conflicted_files })
}

/// Checks explicit files or VCS-discovered conflicted files for conflict markers.
pub(crate) fn check_conflicts(files: &[PathBuf], vcs: VcsChoice) -> Result<CheckSummary, CliError> {
    let targets = discovery::resolve_target_paths(files, vcs)?;
    let results = targets
        .iter()
        .map(|t| check::check_file_at(&t.read_path, &t.display_path))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(CheckSummary { results })
}

/// Checks the active VCS repository for any remaining conflict markers after
/// applying resolutions. Returns `Ok(None)` when not inside a VCS repository,
/// and filters `files` to entries that still contain conflict markers.
pub(crate) fn check_remaining_repo_conflicts(
    vcs: VcsChoice,
) -> Result<Option<JsonCheckOutput>, CliError> {
    match check_conflicts(&[], vcs) {
        Ok(summary) => {
            let mut json = summary.to_json();
            json.files.retain(|f| f.conflict_count > 0);
            Ok(Some(json))
        }
        Err(CliError::Vcs(weavr_vcs::VcsError::NotInRepo)) => Ok(None),
        Err(err) => Err(err),
    }
}

/// Inspects explicit files or VCS-discovered conflicted files and returns structured JSON data.
#[cfg(any(feature = "mcp", test))]
pub(crate) fn inspect_conflicts(
    args: &InspectArgs,
    config: Option<&WeavrConfig>,
) -> Result<JsonInspectOutput, CliError> {
    inspect::inspect_files(args, config)
}

/// Parameters for running headless resolution across resolved file targets.
pub(crate) struct HeadlessRunOptions {
    pub strategy: Strategy,
    pub dedupe: bool,
    pub dry_run: bool,
    pub auto_stage: bool,
    pub ambiguity: AmbiguityPolicy,
}

/// Structured outcome of a headless merge run.
pub(crate) struct HeadlessOutcome {
    pub files: Vec<HeadlessResult>,
    pub json: JsonHeadlessOutput,
    pub any_unresolved: bool,
    pub staged_paths: Vec<PathBuf>,
    pub warnings: Vec<String>,
}

/// Ensures no two resolved targets refer to the same physical file on disk.
fn ensure_unique_targets(targets: &[ResolvedTarget]) -> Result<(), CliError> {
    let mut seen_canonical: HashSet<PathBuf> = HashSet::with_capacity(targets.len());
    for target in targets {
        let canonical =
            std::fs::canonicalize(&target.read_path).unwrap_or_else(|_| target.read_path.clone());
        if !seen_canonical.insert(canonical) {
            return Err(CliError::InvalidArgs(format!(
                "duplicate target file '{}'",
                target.display_path.display()
            )));
        }
    }
    Ok(())
}

/// Runs headless resolution across `targets`, committing writes atomically when `!dry_run`.
pub(crate) fn run_headless_targets(
    targets: &[ResolvedTarget],
    options: &HeadlessRunOptions,
    config: &WeavrConfig,
    backend: Option<&dyn VcsBackend>,
) -> Result<HeadlessOutcome, CliError> {
    ensure_unique_targets(targets)?;

    #[cfg(feature = "ast")]
    let ast_strategy;
    #[cfg(feature = "ast")]
    let ast_handle = if config.ast.enabled {
        ast_strategy = crate::tui::build_ast_strategy(&config.ast);
        headless::AstHandle::some(&ast_strategy)
    } else {
        headless::AstHandle::disabled()
    };
    #[cfg(not(feature = "ast"))]
    let ast_handle = headless::AstHandle::none();

    #[cfg(feature = "ai")]
    let ai_built;
    #[cfg(feature = "ai")]
    let ai_handle = if options.strategy == Strategy::Ai {
        ai_built = crate::validate_and_build_ai(&config.ai)?;
        headless::AiHandle::some(&ai_built.1, &ai_built.0)
    } else {
        headless::AiHandle::none()
    };
    #[cfg(not(feature = "ai"))]
    let ai_handle = headless::AiHandle::none();
    #[cfg(all(not(feature = "ast"), not(feature = "ai")))]
    let _ = config;

    let strategy_name = match options.strategy {
        Strategy::Left => "left",
        Strategy::Right => "right",
        Strategy::Both => "both",
        Strategy::Ast => "ast",
        Strategy::Ai => "ai",
    };

    // Process all files in memory first so errors (e.g. AmbiguousHunks) never
    // leave earlier files partially modified on disk.
    let mut results = Vec::with_capacity(targets.len());
    for target in targets {
        results.push(headless::process_file_at(
            &target.read_path,
            &target.display_path,
            options.strategy,
            options.dedupe,
            &ast_handle,
            &ai_handle,
            options.ambiguity,
        )?);
    }

    if !options.dry_run {
        let writes: Vec<(&Path, &str)> = results
            .iter()
            .filter(|r| r.hunks_resolved > 0)
            .map(|r| (r.write_path.as_path(), r.output.as_str()))
            .collect();
        resolve::commit_files_atomically(&writes)?;
    }

    let mut json_results = Vec::with_capacity(results.len());
    let mut any_unresolved = false;
    let mut staged_paths = Vec::new();
    let mut warnings = Vec::new();

    for result in &results {
        let is_partial = result.is_partial();
        if is_partial {
            any_unresolved = true;
        }
        let written = !options.dry_run && result.hunks_resolved > 0;

        json_results.push(JsonHeadlessFile {
            path: result.path.clone(),
            hunks_resolved: result.hunks_resolved,
            unresolved_hunks: result.unresolved_hunks.clone(),
            strategy: strategy_name.to_string(),
            written,
            hunks: result
                .hunk_metadata
                .iter()
                .map(JsonHunkResult::from)
                .collect(),
        });

        if options.auto_stage && written && !is_partial {
            if let Some(backend) = backend {
                match backend.stage_file(&result.write_path) {
                    Ok(()) => staged_paths.push(result.path.clone()),
                    Err(e) => {
                        warnings.push(format!("{}: staging failed: {e}", result.path.display()));
                    }
                }
            }
        }
    }

    Ok(HeadlessOutcome {
        files: results,
        json: JsonHeadlessOutput {
            results: json_results,
        },
        any_unresolved,
        staged_paths,
        warnings,
    })
}

/// Options controlling re-inspection of remaining hunks after an AST pre-pass.
#[derive(Debug, Clone, Copy)]
pub(crate) struct RemainingInspectOptions {
    pub context_lines: usize,
    pub include_ast_preview: bool,
    pub include_scope: bool,
}

/// Options for running the compound AST pre-pass + remaining-hunk inspection workflow.
pub(crate) struct AstMergeOptions<'a> {
    pub files: &'a [PathBuf],
    pub vcs: VcsChoice,
    pub dry_run: bool,
    pub partial: bool,
    pub auto_stage: bool,
    pub inspect_remaining: Option<RemainingInspectOptions>,
}

/// Outcome of the compound AST pre-pass + optional remaining-hunk inspection.
pub(crate) struct AstMergeOutcome {
    pub headless: HeadlessOutcome,
    pub remaining_files: Option<Vec<JsonInspectFile>>,
}

/// Runs the deterministic AST pre-pass over explicit or VCS-discovered conflicted files,
/// optionally re-parsing remaining conflicted files with fresh hunk IDs, hashes, and context.
pub(crate) fn ast_merge_and_inspect(
    options: &AstMergeOptions<'_>,
    config: &WeavrConfig,
) -> Result<AstMergeOutcome, CliError> {
    let targets = discovery::resolve_target_paths(options.files, options.vcs)?;
    let backend = if options.auto_stage && !options.dry_run {
        discovery::discover_backend(options.vcs)
    } else {
        None
    };

    let run_options = HeadlessRunOptions {
        strategy: Strategy::Ast,
        dedupe: false,
        dry_run: options.dry_run,
        auto_stage: options.auto_stage,
        ambiguity: if options.partial {
            AmbiguityPolicy::PreserveMarkers
        } else {
            AmbiguityPolicy::Fail
        },
    };

    let mut headless = run_headless_targets(&targets, &run_options, config, backend.as_deref())?;
    if options.auto_stage && !options.dry_run && backend.is_none() && !targets.is_empty() {
        headless
            .warnings
            .push("weavr: VCS backend not found, staging disabled".into());
    }

    let remaining_files = if let Some(inspect_opts) = options.inspect_remaining {
        Some(inspect::inspect_remaining_after_headless(
            &targets,
            &headless,
            options.dry_run,
            inspect_opts,
            Some(config),
        )?)
    } else {
        None
    };

    Ok(AstMergeOutcome {
        headless,
        remaining_files,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::VcsChoice;
    use weavr_core::{FileManifest, ManifestHunkResolution, ManifestStrategy, ResolutionManifest};

    fn default_config() -> WeavrConfig {
        WeavrConfig::from_raw(&crate::config::RawConfig::default()).unwrap()
    }

    #[test]
    fn check_conflicts_counts_markers_and_clean_files() {
        let dir = tempfile::tempdir().unwrap();
        let conflicted = dir.path().join("a.rs");
        let clean = dir.path().join("b.rs");
        std::fs::write(
            &conflicted,
            "<<<<<<< HEAD\nfn a() { 1 }\n=======\nfn a() { 2 }\n>>>>>>> branch\n",
        )
        .unwrap();
        std::fs::write(&clean, "fn b() {}\n").unwrap();

        let summary = check_conflicts(&[conflicted, clean], VcsChoice::Auto).unwrap();
        assert!(summary.has_conflicts());
        let json = summary.to_json();
        assert_eq!(json.total_conflicts, 1);
        assert_eq!(json.files.len(), 2);
        assert_eq!(json.files[0].conflict_count, 1);
        assert_eq!(json.files[1].conflict_count, 0);
    }

    #[test]
    fn write_proposals_validates_and_roundtrips_with_proposals_loader() {
        let dir = tempfile::tempdir().unwrap();
        let conflicted = dir.path().join("lib.rs");
        let original = "before\n<<<<<<< HEAD\nfn foo() { 1 }\n=======\nfn foo() { 2 }\n>>>>>>> branch\nafter\n";
        std::fs::write(&conflicted, original).unwrap();

        let inspected = inspect_conflicts(
            &InspectArgs {
                files: vec![conflicted.clone()],
                vcs: VcsChoice::Auto,
                context_lines: 3,
                include_ast_preview: false,
                include_scope: false,
                apply_ast: false,
                dry_run: false,
                auto_stage: false,
                no_stage: false,
            },
            None,
        )
        .unwrap();
        let hash = inspected.files[0].hunks[0].content_hash.clone();

        let manifest = ResolutionManifest {
            version: weavr_core::MANIFEST_VERSION,
            files: vec![FileManifest {
                path: conflicted.clone(),
                resolutions: vec![ManifestHunkResolution {
                    hunk_id: 0,
                    expected_hash: Some(hash),
                    strategy: ManifestStrategy::Manual,
                    content: Some("fn foo() { 1 + 2 }".into()),
                    confidence: Some(91),
                    rationale: Some("Combine both implementations".into()),
                }],
            }],
        };

        let proposals_file = dir.path().join("proposals.json");
        let outcome = resolve::write_proposals(
            &manifest,
            &proposals_file,
            resolve::ResolveOptions {
                dry_run: false,
                fail_on_ambiguous: true,
                dedupe: false,
                auto_stage: false,
                vcs: VcsChoice::Auto,
            },
            &default_config(),
        )
        .unwrap();

        assert!(outcome.proposals_written);
        assert!(!outcome.results[0].written);
        // Source file must remain untouched!
        assert_eq!(std::fs::read_to_string(&conflicted).unwrap(), original);

        // Proposals file must load cleanly via `weavr --proposals` loader
        let loaded =
            crate::proposals::load_proposals(&proposals_file, &[], &default_config()).unwrap();
        assert_eq!(loaded.len(), 1);
        let prop = loaded[0]
            .proposals
            .proposal_for(weavr_core::HunkId(0))
            .unwrap();
        assert_eq!(prop.resolution.content, "fn foo() { 1 + 2 }");
        assert_eq!(prop.confidence, Some(91));
        assert_eq!(
            prop.rationale.as_deref(),
            Some("Combine both implementations")
        );
    }

    #[test]
    fn write_proposals_rejects_stale_hash_without_writing_manifest() {
        let dir = tempfile::tempdir().unwrap();
        let conflicted = dir.path().join("lib.rs");
        std::fs::write(
            &conflicted,
            "<<<<<<< HEAD\nfn foo() { 1 }\n=======\nfn foo() { 2 }\n>>>>>>> branch\n",
        )
        .unwrap();

        let manifest = ResolutionManifest {
            version: weavr_core::MANIFEST_VERSION,
            files: vec![FileManifest {
                path: conflicted,
                resolutions: vec![ManifestHunkResolution {
                    hunk_id: 0,
                    expected_hash: Some("deadbeefdeadbeef".into()),
                    strategy: ManifestStrategy::Left,
                    content: None,
                    confidence: None,
                    rationale: None,
                }],
            }],
        };

        let proposals_file = dir.path().join("proposals.json");
        let err = resolve::write_proposals(
            &manifest,
            &proposals_file,
            resolve::ResolveOptions {
                dry_run: false,
                fail_on_ambiguous: false,
                dedupe: false,
                auto_stage: false,
                vcs: VcsChoice::Auto,
            },
            &default_config(),
        )
        .unwrap_err();

        assert!(matches!(err, CliError::HashMismatch { .. }));
        assert!(!proposals_file.exists());
    }

    #[test]
    fn write_proposals_guards_path_and_quotes_review_command() {
        let dir = tempfile::tempdir().unwrap();
        let conflicted = dir.path().join("lib.rs");
        let original = "<<<<<<< HEAD\nfn foo() { 1 }\n=======\nfn foo() { 2 }\n>>>>>>> branch\n";
        std::fs::write(&conflicted, original).unwrap();

        let manifest = ResolutionManifest {
            version: weavr_core::MANIFEST_VERSION,
            files: vec![FileManifest {
                path: conflicted.clone(),
                resolutions: vec![ManifestHunkResolution {
                    hunk_id: 0,
                    expected_hash: None,
                    strategy: ManifestStrategy::Left,
                    content: None,
                    confidence: None,
                    rationale: None,
                }],
            }],
        };

        let opts = resolve::ResolveOptions {
            dry_run: false,
            fail_on_ambiguous: false,
            dedupe: false,
            auto_stage: false,
            vcs: VcsChoice::Auto,
        };

        // Empty and "-" paths are rejected
        assert!(
            resolve::write_proposals(&manifest, Path::new(""), opts, &default_config()).is_err()
        );
        assert!(
            resolve::write_proposals(&manifest, Path::new("-"), opts, &default_config()).is_err()
        );

        // Colliding with target source file is rejected and leaves source untouched
        let err = resolve::write_proposals(&manifest, &conflicted, opts, &default_config())
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("cannot overwrite conflicted target file"),
            "{err}"
        );
        assert_eq!(std::fs::read_to_string(&conflicted).unwrap(), original);

        // Path with spaces is shell-quoted in review_command
        let spaced = dir.path().join("my proposals.json");
        let outcome =
            resolve::write_proposals(&manifest, &spaced, opts, &default_config()).unwrap();
        assert!(
            outcome.review_command.contains('\''),
            "expected shell-quoted review_command, got: {}",
            outcome.review_command
        );
    }

    #[test]
    fn run_headless_targets_rejects_duplicate_canonical_paths() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.rs");
        std::fs::write(&file, "<<<<<<< HEAD\na\n=======\nb\n>>>>>>> branch\n").unwrap();

        let targets = vec![
            ResolvedTarget {
                display_path: file.clone(),
                read_path: file.clone(),
            },
            ResolvedTarget {
                display_path: dir.path().join("./a.rs"),
                read_path: dir.path().join("./a.rs"),
            },
        ];

        let err = run_headless_targets(
            &targets,
            &HeadlessRunOptions {
                strategy: Strategy::Left,
                dedupe: false,
                dry_run: true,
                auto_stage: false,
                ambiguity: AmbiguityPolicy::Fail,
            },
            &default_config(),
            None,
        )
        .err()
        .expect("expected duplicate target file error")
        .to_string();
        assert!(err.contains("duplicate target file"), "{err}");
    }
}
