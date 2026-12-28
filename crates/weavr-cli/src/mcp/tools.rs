//! MCP tool definitions, JSON Schemas, annotations, and thin dispatch over the
//! shared internal service layer.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use weavr_core::{
    FileManifest, ManifestHunkResolution, ManifestStrategy, ResolutionManifest, ResolveInput,
    MANIFEST_VERSION,
};

use crate::cli::{InspectArgs, VcsChoice};
use crate::config::WeavrConfig;
use crate::error::CliError;
use crate::mcp::rpc_error;
use crate::output::JsonAstMergeOutput;
use crate::resolve::{self, ResolveOptions};
use crate::service::{self, AstMergeOptions, RemainingInspectOptions};

/// Protocol-level error returned as a JSON-RPC `error` object (e.g. `-32602`).
pub(crate) struct ProtocolError {
    pub code: i64,
    pub message: String,
}

impl ProtocolError {
    fn invalid_params(message: impl Into<String>) -> Self {
        Self {
            code: rpc_error::INVALID_PARAMS,
            message: message.into(),
        }
    }
}

/// MCP tool annotations (`2025-03-26` specification).
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
#[allow(clippy::struct_excessive_bools)]
pub(crate) struct ToolAnnotations {
    pub title: &'static str,
    pub read_only_hint: bool,
    pub destructive_hint: bool,
    pub idempotent_hint: bool,
    pub open_world_hint: bool,
}

/// MCP tool definition entry returned by `tools/list`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ToolDefinition {
    pub name: &'static str,
    pub description: &'static str,
    pub input_schema: Value,
    pub annotations: ToolAnnotations,
}

/// Single content item in an MCP `tools/call` response.
#[derive(Debug, Serialize)]
pub(crate) struct ToolContent {
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub text: String,
}

/// Result envelope for MCP `tools/call`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CallToolResult {
    pub content: Vec<ToolContent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_error: Option<bool>,
}

impl CallToolResult {
    fn json_ok<T: Serialize>(payload: &T) -> Result<Self, ProtocolError> {
        let text = serde_json::to_string_pretty(payload).map_err(|e| ProtocolError {
            code: rpc_error::INTERNAL_ERROR,
            message: format!("Failed to serialize tool payload: {e}"),
        })?;
        Ok(Self {
            content: vec![ToolContent { kind: "text", text }],
            is_error: None,
        })
    }

    fn tool_error(err: &CliError) -> Self {
        Self {
            content: vec![ToolContent {
                kind: "text",
                text: err.to_string(),
            }],
            is_error: Some(true),
        }
    }
}

/// Parameters for `tools/call`.
#[derive(Debug, Deserialize)]
struct CallToolParams {
    name: String,
    #[serde(default)]
    arguments: Option<Value>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ListConflictsArgs {
    #[serde(default)]
    vcs: Option<VcsChoice>,
}

/// Default context lines for MCP inspection tools (`inspect_conflicts` and `ast_merge_conflicts`).
const DEFAULT_MCP_CONTEXT_LINES: usize = 8;

const fn default_mcp_context_lines() -> usize {
    DEFAULT_MCP_CONTEXT_LINES
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct InspectConflictsArgs {
    #[serde(default)]
    files: Vec<PathBuf>,
    #[serde(default)]
    vcs: Option<VcsChoice>,
    #[serde(default = "default_mcp_context_lines")]
    context_lines: usize,
    #[serde(default)]
    include_ast_preview: bool,
    #[serde(default = "default_true")]
    include_scope: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(clippy::struct_excessive_bools)]
struct AstMergeConflictsArgs {
    #[serde(default)]
    files: Vec<PathBuf>,
    #[serde(default)]
    vcs: Option<VcsChoice>,
    #[serde(default)]
    dry_run: bool,
    #[serde(default = "default_true")]
    partial: bool,
    #[serde(default)]
    auto_stage: bool,
    #[serde(default = "default_true")]
    inspect_remaining: bool,
    #[serde(default = "default_mcp_context_lines")]
    context_lines: usize,
    #[serde(default = "default_true")]
    include_scope: bool,
}

const fn default_true() -> bool {
    true
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct McpHunkResolution {
    hunk_id: u32,
    #[serde(default)]
    expected_hash: Option<String>,
    strategy: ManifestStrategy,
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    confidence: Option<u8>,
    #[serde(default)]
    rationale: Option<String>,
}

impl From<McpHunkResolution> for ManifestHunkResolution {
    fn from(r: McpHunkResolution) -> Self {
        Self {
            hunk_id: r.hunk_id,
            expected_hash: r.expected_hash,
            strategy: r.strategy,
            content: r.content,
            confidence: r.confidence,
            rationale: r.rationale,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct McpFileManifest {
    path: PathBuf,
    resolutions: Vec<McpHunkResolution>,
}

impl From<McpFileManifest> for FileManifest {
    fn from(f: McpFileManifest) -> Self {
        Self {
            path: f.path,
            resolutions: f.resolutions.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(clippy::struct_excessive_bools)]
struct ApplyResolutionsArgs {
    files: Vec<McpFileManifest>,
    #[serde(default)]
    dry_run: bool,
    #[serde(default)]
    fail_on_ambiguous: bool,
    #[serde(default)]
    dedupe: bool,
    #[serde(default)]
    auto_stage: bool,
    #[serde(default)]
    vcs: Option<VcsChoice>,
    #[serde(default)]
    proposals_path: Option<PathBuf>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct CheckConflictsArgs {
    #[serde(default)]
    files: Vec<PathBuf>,
    #[serde(default)]
    vcs: Option<VcsChoice>,
}

/// Optional warning-augmented wrapper when a tool produces non-fatal warnings.
#[derive(Debug, Serialize)]
struct ApplyOutputWithWarnings<T: Serialize> {
    #[serde(flatten)]
    payload: T,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    warnings: Vec<String>,
}

/// Returns the static list of all 5 MCP tool definitions and schemas.
#[must_use]
#[allow(clippy::too_many_lines)]
pub(crate) fn tool_definitions() -> Vec<ToolDefinition> {
    let vcs_schema = json!({
        "type": "string",
        "enum": ["auto", "git", "jj"],
        "default": "auto",
        "description": "VCS backend to use (auto tries jj first, then git)."
    });

    let resolution_strategies: &[&str] = match (cfg!(feature = "ast"), cfg!(feature = "ai")) {
        (true, true) => &["left", "right", "both", "manual", "ast", "ai"],
        (true, false) => &["left", "right", "both", "manual", "ast"],
        (false, true) => &["left", "right", "both", "manual", "ai"],
        (false, false) => &["left", "right", "both", "manual"],
    };

    vec![
        ToolDefinition {
            name: "list_conflicts",
            description: "Discover conflicted files in the current Git or Jujutsu (jj) repository.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "vcs": vcs_schema
                },
                "additionalProperties": false
            }),
            annotations: ToolAnnotations {
                title: "List Conflicted Files",
                read_only_hint: true,
                destructive_hint: false,
                idempotent_hint: true,
                open_world_hint: false,
            },
        },
        ToolDefinition {
            name: "inspect_conflicts",
            description: "Read-only conflict inspection (no files modified). Parses conflict hunks from specified or VCS-discovered files, returning hunk IDs, deterministic 16-char hex content_hash values, left/right/base sides, surrounding context lines (default: 8), enclosing symbol/signature scope metadata (default: true for Rust, C#, TypeScript, Go), and optional deterministic AST merge previews. Use this for proposal-only / review-only workflows (with include_ast_preview: true). When authorized to resolve conflicts directly, prefer ast_merge_conflicts (with inspect_remaining: true, the default) to merge structural hunks and inspect remaining conflicts in a single call.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "files": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "File paths to inspect. When omitted or empty, auto-discovers conflicted files via VCS."
                    },
                    "vcs": vcs_schema,
                    "context_lines": {
                        "type": "integer",
                        "minimum": 0,
                        "default": DEFAULT_MCP_CONTEXT_LINES,
                        "description": "Number of context lines to include before and after each conflict hunk."
                    },
                    "include_ast_preview": {
                        "type": "boolean",
                        "default": false,
                        "description": "Include deterministic AST merge availability and preview per hunk (when compiled with AST support)."
                    },
                    "include_scope": {
                        "type": "boolean",
                        "default": true,
                        "description": "Include enclosing symbol/signature scope metadata per hunk for AST-supported languages (Rust, C#, TypeScript, Go); gracefully omitted for unsupported languages or parse errors."
                    }
                },
                "additionalProperties": false
            }),
            annotations: ToolAnnotations {
                title: "Inspect Merge Conflicts",
                read_only_hint: true,
                destructive_hint: false,
                idempotent_hint: true,
                open_world_hint: false,
            },
        },
        ToolDefinition {
            name: "ast_merge_conflicts",
            description: "Primary single-call entry point for direct conflict resolution: auto-discovers conflicted files, applies deterministic AST structural merges to unambiguous hunks (imports, disjoint declarations) while preserving markers for ambiguous hunks (partial: true), and immediately returns freshly re-indexed remaining_files (hunk IDs, content_hash values, left/right/base, context lines, and enclosing scope metadata) when inspect_remaining is true (default). Supports dry_run preview.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "files": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "File paths to merge. When omitted or empty, auto-discovers conflicted files via VCS."
                    },
                    "vcs": vcs_schema,
                    "dry_run": {
                        "type": "boolean",
                        "default": false,
                        "description": "Preview AST merge results (and simulated remaining_files) without modifying files on disk."
                    },
                    "partial": {
                        "type": "boolean",
                        "default": true,
                        "description": "Apply AST-resolved hunks and preserve conflict markers for ambiguous hunks. When false, fails without modifying any file if any hunk cannot be resolved by AST."
                    },
                    "auto_stage": {
                        "type": "boolean",
                        "default": false,
                        "description": "Stage fully resolved files via VCS after writing (ignored when dry_run is true or hunks remain unresolved)."
                    },
                    "inspect_remaining": {
                        "type": "boolean",
                        "default": true,
                        "description": "Immediately re-parse remaining conflicted files after AST merge and return remaining_files with fresh hunk IDs, content_hash values, surrounding context, and enclosing scope."
                    },
                    "context_lines": {
                        "type": "integer",
                        "minimum": 0,
                        "default": DEFAULT_MCP_CONTEXT_LINES,
                        "description": "Number of context lines before and after each remaining conflict hunk when inspect_remaining is true."
                    },
                    "include_scope": {
                        "type": "boolean",
                        "default": true,
                        "description": "Include enclosing symbol/signature scope metadata per remaining hunk when inspect_remaining is true."
                    }
                },
                "additionalProperties": false
            }),
            annotations: ToolAnnotations {
                title: "AST Pre-Pass Merge",
                read_only_hint: false,
                destructive_hint: false,
                idempotent_hint: true,
                open_world_hint: false,
            },
        },
        ToolDefinition {
            name: "apply_resolutions",
            description: "Validate and apply hash-guarded per-hunk merge resolutions across one or more files. Validates all files, hunk IDs, and expected_hash values in memory before writing atomically, and returns remaining_repo_conflicts (so no trailing check_conflicts call is needed). Supports dry_run, fail_on_ambiguous, and proposals_path to write a version 1 manifest for human review in `weavr --proposals` without modifying conflicted source files.",
            input_schema: json!({
                "type": "object",
                "required": ["files"],
                "properties": {
                    "files": {
                        "type": "array",
                        "description": "Per-file hunk resolutions matching the version 1 weavr resolution manifest schema.",
                        "items": {
                            "type": "object",
                            "required": ["path", "resolutions"],
                            "properties": {
                                "path": {
                                    "type": "string",
                                    "description": "Path to the conflicted file."
                                },
                                "resolutions": {
                                    "type": "array",
                                    "items": {
                                        "type": "object",
                                        "required": ["hunk_id", "strategy"],
                                        "properties": {
                                            "hunk_id": {
                                                "type": "integer",
                                                "minimum": 0,
                                                "description": "Zero-based hunk ID from ast_merge_conflicts or inspect_conflicts."
                                            },
                                            "expected_hash": {
                                                "type": "string",
                                                "description": "Optional 16-char hex content_hash from ast_merge_conflicts or inspect_conflicts to guard against concurrent edits."
                                            },
                                            "strategy": {
                                                "type": "string",
                                                "enum": resolution_strategies,
                                                "description": "Resolution strategy to apply to this hunk."
                                            },
                                            "content": {
                                                "type": "string",
                                                "description": "Explicit replacement text (required when strategy is 'manual'; must not contain conflict markers)."
                                            },
                                            "confidence": {
                                                "type": "integer",
                                                "minimum": 0,
                                                "maximum": 100,
                                                "description": "Optional confidence score (0-100)."
                                            },
                                            "rationale": {
                                                "type": "string",
                                                "description": "Optional human-readable rationale for this resolution."
                                            }
                                        },
                                        "additionalProperties": false
                                    }
                                }
                            },
                            "additionalProperties": false
                        }
                    },
                    "dry_run": {
                        "type": "boolean",
                        "default": false,
                        "description": "Validate and preview resolutions without writing files."
                    },
                    "fail_on_ambiguous": {
                        "type": "boolean",
                        "default": false,
                        "description": "Fail without writing any file if any conflict hunk in a target file has no resolution."
                    },
                    "dedupe": {
                        "type": "boolean",
                        "default": false,
                        "description": "Enable line deduplication for 'both' strategy entries."
                    },
                    "auto_stage": {
                        "type": "boolean",
                        "default": false,
                        "description": "Stage fully resolved files via VCS after writing (cannot be combined with proposals_path)."
                    },
                    "vcs": vcs_schema,
                    "proposals_path": {
                        "type": "string",
                        "description": "If set, validates all resolutions against disk and writes a version 1 proposals manifest JSON file to this path for TUI review (`weavr --proposals <path>`) instead of modifying conflicted source files."
                    }
                },
                "additionalProperties": false
            }),
            annotations: ToolAnnotations {
                title: "Apply Merge Resolutions",
                read_only_hint: false,
                destructive_hint: true,
                idempotent_hint: false,
                open_world_hint: false,
            },
        },
        ToolDefinition {
            name: "check_conflicts",
            description: "Check specified or VCS-discovered files for remaining conflict markers (Git 2-way/diff3 and Jujutsu snapshot/diff) and return per-file conflict counts and total conflicts.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "files": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "File paths to check. When omitted or empty, auto-discovers conflicted files via VCS."
                    },
                    "vcs": vcs_schema
                },
                "additionalProperties": false
            }),
            annotations: ToolAnnotations {
                title: "Check Remaining Conflicts",
                read_only_hint: true,
                destructive_hint: false,
                idempotent_hint: true,
                open_world_hint: false,
            },
        },
    ]
}

/// Parses typed tool arguments, treating missing or `null` arguments as `{}`.
fn parse_args<T: for<'de> Deserialize<'de>>(arguments: Option<Value>) -> Result<T, ProtocolError> {
    let raw = match arguments {
        Some(Value::Null) | None => json!({}),
        Some(value) => value,
    };
    serde_json::from_value(raw)
        .map_err(|e| ProtocolError::invalid_params(format!("Invalid tool arguments: {e}")))
}

/// Handles the `apply_resolutions` MCP tool call (direct apply or proposals manifest).
fn handle_apply_resolutions(
    arguments: Option<Value>,
    default_vcs: VcsChoice,
    config: &WeavrConfig,
) -> Result<CallToolResult, ProtocolError> {
    let args: ApplyResolutionsArgs = parse_args(arguments)?;
    let manifest = ResolutionManifest {
        version: MANIFEST_VERSION,
        files: args.files.into_iter().map(Into::into).collect(),
    };
    if let Err(err) = manifest.validate() {
        return Ok(CallToolResult::tool_error(&CliError::InvalidArgs(
            err.to_string(),
        )));
    }
    let options = ResolveOptions {
        dry_run: args.dry_run,
        fail_on_ambiguous: args.fail_on_ambiguous,
        dedupe: args.dedupe,
        auto_stage: args.auto_stage,
        vcs: args.vcs.unwrap_or(default_vcs),
    };

    if let Some(ref proposals_path) = args.proposals_path {
        match resolve::write_proposals(&manifest, proposals_path, options, config) {
            Ok(outcome) => CallToolResult::json_ok(&outcome),
            Err(err) => Ok(CallToolResult::tool_error(&err)),
        }
    } else {
        let input = ResolveInput::Manifest(manifest);
        match resolve::apply_resolutions(&input, &[], options, config) {
            Ok(outcome) => CallToolResult::json_ok(&ApplyOutputWithWarnings {
                payload: outcome.json,
                warnings: outcome.warnings,
            }),
            Err(err) => Ok(CallToolResult::tool_error(&err)),
        }
    }
}

/// Dispatches an MCP `tools/call` request to the shared internal service layer.
pub(crate) fn dispatch_tool_call(
    params: Option<Value>,
    default_vcs: VcsChoice,
    config: &WeavrConfig,
) -> Result<CallToolResult, ProtocolError> {
    let raw_params = params.ok_or_else(|| {
        ProtocolError::invalid_params("tools/call requires params with a tool name")
    })?;
    let call: CallToolParams = serde_json::from_value(raw_params)
        .map_err(|e| ProtocolError::invalid_params(format!("Invalid tools/call params: {e}")))?;

    match call.name.as_str() {
        "list_conflicts" => {
            let args: ListConflictsArgs = parse_args(call.arguments)?;
            let vcs = args.vcs.unwrap_or(default_vcs);
            match service::list_conflicts(vcs) {
                Ok(output) => CallToolResult::json_ok(&output),
                Err(err) => Ok(CallToolResult::tool_error(&err)),
            }
        }
        "inspect_conflicts" => {
            let args: InspectConflictsArgs = parse_args(call.arguments)?;
            let inspect_args = InspectArgs {
                files: args.files,
                vcs: args.vcs.unwrap_or(default_vcs),
                context_lines: args.context_lines,
                include_ast_preview: args.include_ast_preview,
                include_scope: args.include_scope,
                apply_ast: false,
                dry_run: false,
                auto_stage: false,
                no_stage: false,
            };
            let cfg_opt = args.include_ast_preview.then_some(config);
            match service::inspect_conflicts(&inspect_args, cfg_opt) {
                Ok(output) => CallToolResult::json_ok(&output),
                Err(err) => Ok(CallToolResult::tool_error(&err)),
            }
        }
        "ast_merge_conflicts" => {
            let args: AstMergeConflictsArgs = parse_args(call.arguments)?;
            let vcs = args.vcs.unwrap_or(default_vcs);
            let inspect_remaining = args.inspect_remaining.then_some(RemainingInspectOptions {
                context_lines: args.context_lines,
                include_ast_preview: false,
                include_scope: args.include_scope,
            });
            match service::ast_merge_and_inspect(
                &AstMergeOptions {
                    files: &args.files,
                    vcs,
                    dry_run: args.dry_run,
                    partial: args.partial,
                    auto_stage: args.auto_stage,
                    inspect_remaining,
                },
                config,
            ) {
                Ok(outcome) => CallToolResult::json_ok(&JsonAstMergeOutput {
                    results: outcome.headless.json.results,
                    remaining_files: outcome.remaining_files,
                    warnings: outcome.headless.warnings,
                }),
                Err(err) => Ok(CallToolResult::tool_error(&err)),
            }
        }
        "apply_resolutions" => handle_apply_resolutions(call.arguments, default_vcs, config),
        "check_conflicts" => {
            let args: CheckConflictsArgs = parse_args(call.arguments)?;
            let vcs = args.vcs.unwrap_or(default_vcs);
            match service::check_conflicts(&args.files, vcs) {
                Ok(summary) => CallToolResult::json_ok(&summary.to_json()),
                Err(err) => Ok(CallToolResult::tool_error(&err)),
            }
        }
        other => Err(ProtocolError::invalid_params(format!(
            "Unknown tool: {other}"
        ))),
    }
}
