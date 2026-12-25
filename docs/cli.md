# CLI Reference

## Usage

```
weavr [OPTIONS] [FILE...]
weavr <COMMAND>
```

## Modes

weavr has four operating modes:

| Mode | Flag | Description |
|------|------|-------------|
| TUI (default) | — | Interactive three-pane merge resolver |
| Headless | `--headless` | Automatic resolution, no UI |
| List | `--list` | Print conflicted files and exit |
| Check | `--check` | Check for conflicts and exit (no resolution) |

## Global flags

| Flag | Type | Default | Description |
|------|------|---------|-------------|
| `--vcs` | `auto\|git\|jj` | `auto` | VCS backend (auto-detects; tries jj first) |
| `--config` | `PATH` | — | Configuration file path |
| `--theme` | `THEME` | — | Theme name (overrides config) |
| `--format` | `text\|json` | `text` | Output format |
| `--auto-stage` | flag | `false` | Stage resolved files after writing |
| `--no-stage` | flag | `false` | Disable staging entirely (no auto-stage, no prompt) |

### Headless mode flags

These flags require `--headless`:

| Flag | Type | Default | Description |
|------|------|---------|-------------|
| `--strategy` | `left\|right\|both\|ast\|ai` | — | Resolution strategy |
| `--dedupe` | flag | `false` | Deduplicate for accept-both |
| `--dry-run` | flag | `false` | Print result without writing |
| `--fallback-strategy` | `left\|right\|both` | — | Fallback when AST or AI cannot resolve a hunk |
| `--fail-on-ambiguous` | flag | `false` | Exit 1 without writing if any hunk can't be auto-resolved |
| `--partial` | flag | `false` | Apply resolved hunks and preserve conflict markers for unresolved hunks (exits 1 if any remain; conflicts with `--fail-on-ambiguous` and `--fallback-strategy`) |

### Check mode flags

| Flag | Type | Default | Description |
|------|------|---------|-------------|
| `--quiet` | flag | `false` | Suppress output (exit code only); requires `--check` |

## Subcommands

### `weavr init`

Initialize weavr in the current repository.

```bash
weavr init [OPTIONS]
```

| Flag | Default | Description |
|------|---------|-------------|
| `--force` | — | Overwrite existing config files |
| `--no-git` | — | Skip Git merge driver setup |
| `--global` | — | Configure merge driver in `~/.gitconfig` (conflicts with `--no-git`) |
| `--patterns` | `*.rs` | File patterns for `.gitattributes` (comma-separated) |
| `--no-jj` | — | Skip jj merge tool setup (requires `jj` feature) |
| `--jj-scope` | `repo` | Scope for jj config: `repo` or `user` (requires `jj` feature) |

**What init does:**
1. Creates `.weavr.toml` with documented defaults
2. Sets `merge.weavr.driver` in `.git/config` (or `~/.gitconfig` with `--global`)
3. Adds patterns to `.gitattributes`
4. Configures jj merge tool (if `jj` feature is enabled)

### `weavr merge-driver`

Run as a Git merge driver. Typically invoked by Git, not directly.

```bash
weavr merge-driver [OPTIONS] <BASE> <OURS> <THEIRS> [MARKER_SIZE] [PATH]
```

| Positional | Git variable | Description |
|------------|-------------|-------------|
| `BASE` | `%O` | Base (ancestor) version |
| `OURS` | `%A` | Current version (result written here) |
| `THEIRS` | `%B` | Other version |
| `MARKER_SIZE` | `%L` | Conflict marker size |
| `PATH` | `%P` | Pathname of the merged file |

| Flag | Description |
|------|-------------|
| `--strategy` | Resolution strategy (overrides config) |
| `--output` | Write result to separate file instead of overwriting ours |
| `--fallback-strategy` | Fallback when AST or AI cannot resolve a hunk (for AST, omitting preserves conflict markers and exits `1`; for AI, defaults to `left`) |
| `--format` | Output format (JSON written to stderr) |
| `--log-file` | Path to append JSON log output (requires `--format=json`) |

When `--strategy=ast` is used, `weavr merge-driver` detects the language from `%P` (`PATH`). If all hunks resolve structurally, it writes the merged output and exits `0`. If some hunks remain ambiguous and `--fallback-strategy` is not set, it writes the partially resolved output with conflict markers preserved for the remaining hunks and exits `1` so Git/jj marks the file conflicted with only the ambiguous hunks left.

### `weavr inspect`

Dump structured conflict data as JSON.

```bash
weavr inspect [OPTIONS] [FILE...]
```

When `FILE...` is omitted, `weavr inspect` auto-discovers conflicted files via the active VCS backend (`--vcs`).

| Flag | Default | Description |
|------|---------|-------------|
| `--vcs` | `auto` | VCS backend for auto-discovery (`auto\|git\|jj`) |
| `--context-lines` | `3` | Number of surrounding context lines before and after each conflict hunk |
| `--include-ast-preview` | `false` | Include deterministic AST merge availability and preview per hunk (when compiled with `ast`) |

Each file entry includes `file`, detected `language`, detected conflict `format` (`git`, `jj_snapshot`, or `jj_diff`), and `hunks`. Each hunk includes `id`, a deterministic 16-character hex `content_hash`, `left`, `right`, `base`, `context`, and (when `--include-ast-preview` is set) `ast_preview`.

### `weavr resolve`

Apply per-hunk resolutions from a JSON manifest or single-file map.

```bash
weavr resolve [OPTIONS] [FILE...] --resolutions <PATH>
```

`FILE...` is optional when `--resolutions` supplies a multi-file manifest (target paths are inferred from the manifest; passing `FILE...` filters the manifest to those paths). For the legacy single-file `{ "resolutions": [...] }` format, at least one `FILE` argument is required.

| Flag | Description |
|------|-------------|
| `--resolutions` | Path to JSON resolutions file, or `-` for stdin (required) |
| `--dry-run` | Preview resolved output without writing |
| `--fail-on-ambiguous` | Error if any hunk has no resolution |
| `--dedupe` | Enable deduplication for `both` strategy |
| `--auto-stage` | Stage resolved files |
| `--vcs` | VCS backend |
| `--format` | Output format (`text\|json`) |

**Supported resolution strategies in JSON:** `left`, `right`, `both`, `manual` (requires `"content"`), `ast`, and `ai`.

**Multi-file manifest format:**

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
          "content": "...",
          "confidence": 92,
          "rationale": "Preserved both error variants and updated match arm"
        }
      ]
    }
  ]
}
```

- `expected_hash` (optional): optimistic concurrency check against `content_hash` from `weavr inspect`. All files, hunk IDs, and hashes are validated before any file is written to disk — a mismatch exits with code `2` and leaves all files untouched.
- `confidence` (`0..=100`, optional) and `rationale` (optional): preserved in `weavr resolve --format=json` output for audit logs and downstream review.
- Legacy single-file `{ "resolutions": [...] }` input remains fully supported (and also accepts `expected_hash`, `confidence`, and `rationale`).

**Agent / scripted workflow example:**

```bash
# 1. Auto-discover conflicted files with wider context and AST previews
weavr inspect --context-lines 8 --include-ast-preview > conflicts.json

# 2. Build a hash-guarded multi-file manifest from conflicts.json
# 3. Apply atomically across all files (or pipe via stdin with --resolutions -)
weavr resolve --format=json --resolutions manifest.json
```

## Exit codes

| Code | Meaning |
|------|---------|
| `0` | Success (all conflicts resolved) |
| `1` | Unresolved conflicts remain |
| `2` | Error (parse failure, IO error, etc.) |
