//! VCS conflict file discovery and backend auto-detection.

use std::path::{Component, Path, PathBuf};

use weavr_vcs::VcsBackend;

use crate::cli::VcsChoice;
use crate::error::CliError;

/// A resolved target file pairing a CWD-relative display path with its concrete
/// filesystem read/write path.
pub(crate) struct ResolvedTarget {
    /// Path emitted in output (valid relative to CWD).
    pub display_path: PathBuf,
    /// Concrete filesystem path to read/write.
    pub read_path: PathBuf,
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

/// Resolves target files from explicit paths or auto-discovery via VCS.
///
/// When auto-discovering via VCS, each file is read from `backend.root().join(rel)`
/// (never probing CWD first, avoiding decoy same-name files) and emitted as a path
/// valid from the current working directory so downstream commands work from any
/// subdirectory.
pub(crate) fn resolve_target_paths(
    files: &[PathBuf],
    vcs: VcsChoice,
) -> Result<Vec<ResolvedTarget>, CliError> {
    if files.is_empty() {
        let backend = discover_backend(vcs).ok_or(CliError::Vcs(weavr_vcs::VcsError::NotInRepo))?;
        let root = backend.root().to_path_buf();
        let discovered = discover_conflicted_files(backend.as_ref())?;
        let cwd_canon = std::env::current_dir()
            .ok()
            .and_then(|d| std::fs::canonicalize(d).ok());

        let targets = discovered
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
                ResolvedTarget {
                    display_path,
                    read_path,
                }
            })
            .collect();
        Ok(targets)
    } else {
        Ok(files
            .iter()
            .map(|p| ResolvedTarget {
                display_path: p.clone(),
                read_path: p.clone(),
            })
            .collect())
    }
}

/// Discovers the VCS backend based on the user's choice.
///
/// - `Auto`: tries jj first (for colocated repos), then falls back to git.
/// - `Git`: only tries git.
/// - `Jj`: only tries jj.
///
/// Returns `None` if no backend can be discovered for the given choice.
pub fn discover_backend(vcs_choice: VcsChoice) -> Option<Box<dyn VcsBackend>> {
    match vcs_choice {
        VcsChoice::Git => try_git(),
        VcsChoice::Jj => try_jj(),
        VcsChoice::Auto => try_jj().or_else(try_git),
    }
}

/// Attempts to discover a Git repository.
fn try_git() -> Option<Box<dyn VcsBackend>> {
    weavr_git::GitRepo::discover()
        .ok()
        .map(|repo| Box::new(repo) as Box<dyn VcsBackend>)
}

/// Attempts to discover a Jujutsu repository.
#[cfg(feature = "jj")]
fn try_jj() -> Option<Box<dyn VcsBackend>> {
    weavr_jj::JjRepo::discover()
        .ok()
        .map(|repo| Box::new(repo) as Box<dyn VcsBackend>)
}

/// Stub when jj feature is disabled.
#[cfg(not(feature = "jj"))]
fn try_jj() -> Option<Box<dyn VcsBackend>> {
    None
}

/// Discovers files with merge conflicts using the given VCS backend.
///
/// First checks for files reported as unmerged by the VCS. If none are found,
/// falls back to scanning modified files for conflict markers — this catches
/// leftover markers when the merge operation has already been completed or aborted.
pub fn discover_conflicted_files(backend: &dyn VcsBackend) -> Result<Vec<PathBuf>, CliError> {
    let files = backend.conflicted_files()?;
    if !files.is_empty() {
        return Ok(files.into_iter().map(|f| f.path).collect());
    }

    // Fallback: scan modified files for leftover conflict markers
    let root = backend.root();
    let modified = backend.modified_files()?;
    let mut with_markers = Vec::new();
    for rel_path in modified {
        let abs_path = root.join(&rel_path);
        if abs_path.is_file() {
            if let Ok(true) = has_conflict_markers(&abs_path) {
                with_markers.push(rel_path);
            }
        }
    }
    Ok(with_markers)
}

/// Checks if a file contains conflict markers (Git, jj snapshot, or jj diff).
pub fn has_conflict_markers(path: &Path) -> Result<bool, CliError> {
    let content = std::fs::read_to_string(path)?;
    Ok(weavr_core::detect_format(&content).is_some())
}

/// Filters provided paths to only those with conflicts, or discovers all via `backend`.
pub fn resolve_files(
    provided: Vec<PathBuf>,
    backend: Option<&dyn VcsBackend>,
) -> Result<Vec<PathBuf>, CliError> {
    if provided.is_empty() {
        let backend = backend.ok_or(CliError::Vcs(weavr_vcs::VcsError::NotInRepo))?;
        let files = discover_conflicted_files(backend)?;
        if files.is_empty() {
            return Err(CliError::NoConflictedFiles);
        }
        Ok(files)
    } else {
        let mut valid = Vec::new();
        for path in provided {
            if !path.exists() {
                return Err(CliError::FileNotFound(path));
            }
            if has_conflict_markers(&path)? {
                valid.push(path);
            }
        }
        if valid.is_empty() {
            Err(CliError::NoConflictedFiles)
        } else {
            Ok(valid)
        }
    }
}
