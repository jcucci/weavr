//! JSON output types for `--format=json` mode.

use std::io::Write;
use std::path::PathBuf;

use serde::Serialize;

/// JSON output for `--check --format=json`.
#[derive(Debug, Serialize)]
pub struct JsonCheckOutput {
    pub files: Vec<JsonCheckFile>,
    pub total_conflicts: usize,
}

/// Per-file entry in check JSON output.
#[derive(Debug, Serialize)]
pub struct JsonCheckFile {
    pub path: PathBuf,
    pub conflict_count: usize,
}

/// JSON output for `--list --format=json`.
#[derive(Debug, Serialize)]
pub struct JsonListOutput {
    pub conflicted_files: Vec<PathBuf>,
}

/// JSON output for `--headless --format=json`.
#[derive(Debug, Serialize)]
pub struct JsonHeadlessOutput {
    pub results: Vec<JsonHeadlessFile>,
}

/// Per-file entry in headless JSON output.
#[derive(Debug, Serialize)]
pub struct JsonHeadlessFile {
    pub path: PathBuf,
    pub hunks_resolved: usize,
    pub unresolved_hunks: Vec<u32>,
    pub strategy: String,
    pub written: bool,
    pub hunks: Vec<JsonHunkResult>,
}

/// Per-hunk resolution metadata for JSON output.
#[derive(Debug, Serialize)]
pub struct JsonHunkResult {
    pub hunk_id: u32,
    pub strategy: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub confidence: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub explanation: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rationale: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// JSON output for `merge-driver --format=json`.
#[derive(Debug, Serialize)]
pub struct JsonMergeDriverOutput {
    pub path: PathBuf,
    pub hunks_resolved: usize,
    pub unresolved_hunks: Vec<u32>,
    pub clean_merge: bool,
    pub written: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strategy: Option<String>,
    pub hunks: Vec<JsonHunkResult>,
}

/// JSON output for `inspect` subcommand.
#[derive(Debug, Serialize)]
pub struct JsonInspectOutput {
    /// Summary of deterministic AST pre-pass when `--apply-ast` was requested.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ast_merge: Option<JsonHeadlessOutput>,
    pub files: Vec<JsonInspectFile>,
}

/// JSON output for MCP `ast_merge_conflicts` (optionally including re-indexed remaining hunks).
#[cfg(feature = "mcp")]
#[derive(Debug, Serialize)]
pub struct JsonAstMergeOutput {
    pub results: Vec<JsonHeadlessFile>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remaining_files: Option<Vec<JsonInspectFile>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

/// Per-file entry in inspect JSON output.
#[derive(Debug, Serialize)]
pub struct JsonInspectFile {
    pub file: PathBuf,
    pub language: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    pub hunks: Vec<JsonInspectHunk>,
}

/// Deterministic AST merge preview for a conflict hunk.
#[derive(Debug, Serialize)]
pub struct JsonAstPreview {
    pub available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub confidence: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Enclosing symbol and scope metadata for a conflict hunk.
#[derive(Debug, Serialize)]
pub struct JsonEnclosingScope {
    pub symbol: String,
    pub signature: String,
    pub start_line: usize,
    pub end_line: usize,
}

#[cfg(feature = "ast")]
impl From<weavr_ast::EnclosingScope> for JsonEnclosingScope {
    fn from(scope: weavr_ast::EnclosingScope) -> Self {
        Self {
            symbol: scope.symbol,
            signature: scope.signature,
            start_line: scope.start_line,
            end_line: scope.end_line,
        }
    }
}

/// Per-hunk entry in inspect JSON output.
#[derive(Debug, Serialize)]
pub struct JsonInspectHunk {
    pub id: u32,
    pub content_hash: String,
    pub left: String,
    pub right: String,
    pub base: Option<String>,
    pub context: JsonInspectContext,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ast_preview: Option<JsonAstPreview>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope: Option<JsonEnclosingScope>,
}

/// Context surrounding a conflict hunk.
#[derive(Debug, Serialize)]
pub struct JsonInspectContext {
    pub before: Vec<String>,
    pub after: Vec<String>,
    pub start_line_left: usize,
    pub start_line_right: usize,
}

/// JSON output for `resolve` subcommand.
#[derive(Debug, Serialize)]
pub struct JsonResolveOutput {
    pub results: Vec<JsonResolveFile>,
    /// Post-resolve conflict summary for the active VCS repository (omitted on `--dry-run` or outside a VCS repo).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remaining_repo_conflicts: Option<JsonCheckOutput>,
}

/// Per-file entry in resolve JSON output.
#[derive(Debug, Serialize)]
pub struct JsonResolveFile {
    pub path: PathBuf,
    pub total_hunks: usize,
    pub resolved_hunks: usize,
    pub unresolved_hunks: Vec<u32>,
    pub written: bool,
    pub hunks: Vec<JsonHunkResult>,
}

/// JSON error wrapper.
#[derive(Debug, Serialize)]
pub struct JsonError {
    pub error: String,
}

/// Serializes the given value as pretty-printed JSON to the given writer.
fn print_json_to<T: Serialize>(writer: &mut impl Write, value: &T) -> Result<(), std::io::Error> {
    serde_json::to_writer_pretty(&mut *writer, value).map_err(std::io::Error::other)?;
    writeln!(writer)?;
    Ok(())
}

/// Serializes the given value as JSON to stdout.
pub fn print_json<T: Serialize>(value: &T) -> Result<(), std::io::Error> {
    let stdout = std::io::stdout();
    let mut handle = stdout.lock();
    print_json_to(&mut handle, value)
}

/// Serializes the given value as JSON to stderr.
pub fn print_json_stderr<T: Serialize>(value: &T) -> Result<(), std::io::Error> {
    let stderr = std::io::stderr();
    let mut handle = stderr.lock();
    print_json_to(&mut handle, value)
}

/// Appends the given value as compact one-line JSON (JSONL) to the specified file.
pub fn print_json_file<T: Serialize>(
    path: &std::path::Path,
    value: &T,
) -> Result<(), std::io::Error> {
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    serde_json::to_writer(&mut file, value).map_err(std::io::Error::other)?;
    writeln!(file)?;
    Ok(())
}

/// Prints a JSON error object to stderr.
pub fn print_json_error(message: &str) {
    let err = JsonError {
        error: message.to_string(),
    };
    let stderr = std::io::stderr();
    let mut handle = stderr.lock();
    if serde_json::to_writer_pretty(&mut handle, &err).is_ok() {
        let _ = writeln!(handle);
    }
}
