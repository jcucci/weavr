# AI Integration

AI-assisted merge resolution in weavr is **agent-first**, opt-in, and never auto-applies without explicit user confirmation.

The primary workflow is **bring your own coding agent** (Claude Code, Codex, Cursor, Aider, custom scripts, etc.) using `weavr inspect`, `weavr resolve`, and `weavr --proposals`. It works out of the box in the default binary with zero HTTP, TLS, or API-key dependencies.

Direct LLM API providers (`weavr-ai`) remain available as an **optional legacy standalone mode** for environments without an external coding agent.

## Portable Agent Skill

weavr ships a portable [Agent Skill](../skills/weavr/SKILL.md) (`skills/weavr/SKILL.md`) following the open `SKILL.md` standard. Unlike an MCP server, a skill has near-zero idle context cost (only its short description is loaded until a conflict occurs), needs no background daemon, and works uniformly across Claude Code, Codex, Antigravity, Gemini CLI, Cursor, OpenCode, and any other coding agent with shell access.

### Install with `skills` CLI

```bash
npx skills add jcucci/weavr
```

### Manual install (copy or symlink)

Clone or download this repository and copy or symlink `skills/weavr/` into your agent's skills directory (project-local or user-global):

| Agent / Harness | Project-local path | User-global path |
|-----------------|--------------------|------------------|
| Universal (Antigravity, OpenCode, Codex, etc.) | `.agents/skills/weavr` | `~/.agents/skills/weavr` |
| Claude Code | `.claude/skills/weavr` | `~/.claude/skills/weavr` |
| Codex | `.codex/skills/weavr` | `~/.codex/skills/weavr` |
| Cursor | `.cursor/skills/weavr` | `~/.cursor/skills/weavr` |
| Gemini CLI | `.gemini/skills/weavr` | `~/.gemini/skills/weavr` |

Example (symlink into `~/.agents/skills/weavr`):

```bash
mkdir -p ~/.agents/skills
ln -s /path/to/weavr/skills/weavr ~/.agents/skills/weavr
```

## Agent-First Workflow (Primary)

Coding agents already running in your repository can read surrounding modules, types, git history, and run your test suite—producing dramatically higher-quality merges than isolated single-hunk API calls.

### 1. Discover, AST pre-merge, and inspect remaining hunks

For direct resolution, clear unambiguous structural conflicts (such as imports or non-overlapping declarations) and immediately inspect freshly re-indexed remaining hunks in a single command:

```bash
weavr inspect --apply-ast --no-stage --context-lines 8 --include-scope > conflicts.json
```

For read-only / proposal-only workflows (without modifying working-tree files), omit `--apply-ast` and request AST previews instead:

```bash
weavr inspect --context-lines 8 --include-ast-preview --include-scope > conflicts.json
```

Each remaining hunk includes its `id`, a deterministic 16-character hex `content_hash`, `left`, `right`, `base`, surrounding `context`, and optionally `scope` (enclosing symbol/signature and line span when `--include-scope` is set) and `ast_preview` (when `--include-ast-preview` is set).

### 2. Generate a hash-guarded resolution manifest

Using full repository context, your coding agent produces a versioned multi-file JSON manifest (`version: 1`):

```json
{
  "version": 1,
  "files": [
    {
      "path": "src/lib.rs",
      "resolutions": [
        {
          "hunk_id": 0,
          "expected_hash": "a1b2c3d4e5f60708",
          "strategy": "manual",
          "content": "fn merge_both() { /* ... */ }",
          "confidence": 92,
          "rationale": "Preserved both error variants and updated the match arm"
        }
      ]
    }
  ]
}
```

- `expected_hash` guards against concurrent edits since `weavr inspect` ran.
- `confidence` (`0..=100`) and `rationale` are optional metadata shown during TUI review and preserved in JSON output.
- Supported strategies in manifests: `left`, `right`, `both`, `manual` (requires `content`), `ast` (and `ai` only when compiled with `--features ai-*`).

### 3. Review in the TUI or apply atomically

**Interactive TUI review (recommended):**

```bash
weavr --proposals proposals.json
# or pipe directly from stdin (Unix controlling terminal)
cat proposals.json | weavr --proposals -
```

In proposal review mode:
- Each hunk shows ghost-text preview with its confidence badge and strategy label.
- Press `Enter` to accept, `Esc` to dismiss, `?` to inspect the full rationale, or `o`/`t`/`b`/`i`/`e` to override (`i` pre-fills inline editing with the proposal).
- Run `:accept-all` to accept all remaining valid proposals in the active file.
- Proposals whose `expected_hash` no longer matches disk are flagged as **STALE** and skipped so they can never be silently applied.

**Atomic non-interactive application (when explicitly authorized):**

```bash
weavr resolve --resolutions proposals.json --format=json
# or preview without modifying files:
weavr resolve --resolutions proposals.json --dry-run --format=json
```

All files, hunk IDs, and `expected_hash` values are validated in memory before any file is written. In `--format=json` mode, the response also includes `remaining_repo_conflicts` when inside a Git or `jj` repository so agents can verify zero conflicts remain without a follow-up `weavr --check` call.

See [CLI reference](cli.md) and [TUI usage](tui.md#proposal-review---proposals) for complete flags and keybindings.

## Philosophy

- **Agent-first & zero-HTTP by default**: The default and release binaries ship with `jj` and `ast-all` and zero network/LLM dependencies.
- **Opt-in & never auto-apply**: Proposals require explicit review (`--proposals`) or explicit CLI invocation (`weavr resolve`).
- **Hash-guarded**: `expected_hash` ensures proposals match the exact conflict hunks inspected.
- **Transparent**: Confidence scores and rationales are surfaced in both the TUI and JSON logs.
- **Deterministic**: Applying a manifest produces identical, replayable output.

## Built-in Stdio MCP Server (`weavr mcp`)

Enabled by default via the `mcp` feature (zero extra crate dependencies and zero async/tokio overhead), `weavr mcp` exposes a lightweight, synchronous stdio MCP server over newline-delimited JSON-RPC 2.0 that delegates directly to the same internal service layer as the CLI.

### Choosing CLI + Skill vs. MCP

| Integration | Best for | Trade-offs |
|-------------|----------|------------|
| **CLI + `SKILL.md` (default)** | Coding agents with shell access (Claude Code, Codex, Antigravity, Gemini CLI, Cursor, OpenCode) | Near-zero idle context cost (skill loads only when conflicts appear), works in the default binary, no server process |
| **Stdio MCP (`weavr mcp`)** | Sandboxed / IDE agents with strict shell-approval policies, or hosts that prefer typed JSON Schema tool calls | Tool schemas occupy context while the server is configured; `readOnlyHint: true` lets hosts auto-approve inspection without shell prompts, and multiline `manual` code passes as typed JSON without shell-quoting pitfalls |

### Configure

Both pre-built [GitHub release binaries](https://github.com/jcucci/weavr/releases) and default `crates.io` installs (`cargo binstall weavr-cli` / `cargo install --locked weavr-cli`) include `weavr mcp` out of the box (pass `--no-default-features` to omit it in minimal builds).

Add weavr to your MCP host configuration (for example, Claude Desktop, Cursor, or IDE MCP settings):

```json
{
  "mcpServers": {
    "weavr": {
      "command": "weavr",
      "args": ["mcp"]
    }
  }
}
```

Pass `["mcp", "--vcs", "git"]` (or `"jj"`) if you want a fixed default VCS backend in colocated repositories.

### Exposed MCP tools

| Tool | Annotations | Purpose |
|------|-------------|---------|
| `list_conflicts` | `readOnlyHint: true`, `idempotentHint: true` | Discover conflicted files via Git or `jj` |
| `inspect_conflicts` | `readOnlyHint: true`, `idempotentHint: true` | Read-only inspection returning structured hunks, 16-char `content_hash`, surrounding context (`context_lines: 8` by default), enclosing symbol scope (`include_scope: true` by default), and optional deterministic AST merge previews (best for proposal-only review) |
| `ast_merge_conflicts` | `readOnlyHint: false`, `destructiveHint: false`, `idempotentHint: true` | Primary single-call resolve entry point: runs deterministic AST structural pre-pass (`partial: true` by default; supports `dry_run`) and immediately returns freshly re-indexed `remaining_files` (`inspect_remaining: true`, `context_lines: 8`, `include_scope: true` by default) |
| `apply_resolutions` | `readOnlyHint: false`, `destructiveHint: true`, `idempotentHint: false` | Validate and apply hash-guarded per-hunk resolutions atomically (`dry_run`, `fail_on_ambiguous`, `dedupe`, `auto_stage`) with post-apply `remaining_repo_conflicts`, or pass `proposals_path` to write a `version: 1` manifest for `weavr --proposals` TUI review without modifying conflicted source files |
| `check_conflicts` | `readOnlyHint: true`, `idempotentHint: true` | Verify zero conflict markers remain across specified or VCS-discovered files |

---

## Direct API Providers (`weavr-ai` — Optional Legacy Standalone Mode)

> **Legacy / Opt-in Notice:** Built-in direct API providers (`weavr-ai`) call LLM endpoints directly with isolated single-hunk payloads and limited surrounding context. They are excluded from default builds and release binaries. Prefer the [Agent-First Workflow](#agent-first-workflow-primary) whenever you have an external coding agent available.

### Migrating from built-in `[ai]` providers to external agents

1. Remove the `[ai]` section from `.weavr.toml` / `~/.config/weavr/config.toml` (unknown sections are ignored, so keeping it will not break the default binary, though it will have no effect), and if `[strategies] default = "ai"` is set, change it (for example, to `"ast"` or `"left"`) so `--headless` and `merge-driver` do not fail without the `ai` feature.
2. Switch to the default `weavr` binary (`cargo install weavr-cli` or a GitHub release binary — no `--features ai-*` required).
3. Replace `weavr --headless --strategy ai` or in-TUI `s` calls with:
   - `weavr inspect --context-lines 8 --include-ast-preview` -> have your coding agent produce `proposals.json` -> `weavr --proposals proposals.json` (interactive review) or `weavr resolve --resolutions proposals.json` (scripted apply).

### Feature flags

Direct API provider support is strictly opt-in and must be compiled from source:

| Flag | Provider |
|------|----------|
| `ai-claude` | Anthropic Claude |
| `ai-openai` | OpenAI |
| `ai-local` | Local models (Ollama) |
| `ai-all` | All direct API providers |

```bash
cargo install weavr-cli --features ai-claude
```

The base `ai` flag is automatically enabled by any provider flag and adds `weavr-ai`, `reqwest`, and `tokio` to the build.

### Configuration

Add an `[ai]` section to your config file:

```toml
[ai]
enabled = true
provider = "claude"
timeout = "30s"
min_confidence = 70
auto_suggest = false
```

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `enabled` | bool | — | Enable direct API AI suggestions |
| `provider` | string | — | `claude`, `openai`, or `local` |
| `timeout` | string (duration) | `"30s"` | Request timeout as a human-readable duration (e.g. `"30s"`, `"5m"`) |
| `min_confidence` | int (0–100) | `70` | Minimum confidence threshold as a percentage |
| `auto_suggest` | bool | — | Automatically suggest when focusing an unresolved hunk |

Provider-specific options are configured in nested tables: `[ai.claude]`, `[ai.openai]`, or `[ai.local]`, depending on the selected provider.

### Provider setup

#### Claude

```toml
[ai]
provider = "claude"

[ai.claude]
api_key_env = "ANTHROPIC_API_KEY"
model = "claude-sonnet-4-20250514"
max_tokens = 4096
```

Set the API key in your environment:

```bash
export ANTHROPIC_API_KEY="sk-ant-..."
```

#### OpenAI

```toml
[ai]
provider = "openai"

[ai.openai]
api_key_env = "OPENAI_API_KEY"
model = "gpt-4o"
max_tokens = 4096
```

#### Local (Ollama)

```toml
[ai]
provider = "local"

[ai.local]
endpoint = "http://localhost:11434"
model = "codellama"
```

No API key required. Ensure Ollama is running with the specified model pulled.

### TUI workflow (direct API mode)

| Key | Action |
|-----|--------|
| `s` | Suggest resolution for current hunk |
| `S` | Suggest resolution for all unresolved hunks |
| `?` | Explain the conflict (when suggestion is shown) |
| `Enter` | Accept the suggestion |
| `Esc` | Dismiss the suggestion |

Suggestions appear in the result pane with a confidence score. You can review, accept, or dismiss them individually.

### Headless workflow (direct API mode)

Use `--strategy ai` in headless mode (requires compiling with `--features ai-*`):

```bash
weavr --headless --strategy ai --fallback-strategy left
```

When the provider declines a suggestion (confidence below threshold) or errors, `--fallback-strategy` determines what happens. Without a fallback, the CLI defaults to accepting `left` (unless `--fail-on-ambiguous` is set, in which case it exits with the hunk unresolved).
