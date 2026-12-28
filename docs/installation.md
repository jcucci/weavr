# Installation & Quick Start

## Prebuilt binaries (GitHub Releases)

Download a prebuilt archive for your platform from [GitHub Releases](https://github.com/jcucci/weavr/releases):

| Platform | Target archive |
|----------|----------------|
| Linux (x86_64, glibc) | `weavr-vX.Y.Z-x86_64-unknown-linux-gnu.tar.gz` |
| Linux (x86_64, static musl) | `weavr-vX.Y.Z-x86_64-unknown-linux-musl.tar.gz` |
| Linux (ARM64) | `weavr-vX.Y.Z-aarch64-unknown-linux-gnu.tar.gz` |
| macOS (Apple Silicon) | `weavr-vX.Y.Z-aarch64-apple-darwin.tar.gz` |
| macOS (Intel) | `weavr-vX.Y.Z-x86_64-apple-darwin.tar.gz` |
| Windows (x86_64) | `weavr-vX.Y.Z-x86_64-pc-windows-msvc.zip` |

Prebuilt release binaries include Jujutsu (`jj`) support, all AST & manifest mergers (`ast-all`: Rust, C#, TypeScript, Go, TOML, JSON), the full agent-first workflow (`inspect`, `resolve`, `--proposals`), and the optional stdio MCP server (`weavr mcp`) — with zero HTTP or LLM API dependencies.

```bash
# Example (Linux x86_64) — verify checksum and extract onto your PATH
sha256sum -c sha256sums.txt --ignore-missing
tar xzf weavr-v0.1.0-x86_64-unknown-linux-gnu.tar.gz
mkdir -p ~/.local/bin
install -m 755 weavr ~/.local/bin/weavr
```

## Install from source (`cargo install`)

### Prerequisites

- Rust 1.99 or later (install via [rustup](https://rustup.rs/))
- A C compiler (`cc`/`gcc`/`clang`, or MSVC Build Tools on Windows) for the default `tree-sitter` AST grammars (`ast-csharp`, `ast-typescript`, `ast-go`). For a pure-Rust build with no C compiler required, use `--no-default-features --features jj,ast-rust,ast-toml,ast-json`.

Default source installation includes `jj` and `ast-all` with zero HTTP or LLM API dependencies:

```bash
cargo install weavr-cli
```

### Custom feature flags

```bash
# Minimal build (no jj, no AST mergers)
cargo install weavr-cli --no-default-features

# Only Rust and TypeScript AST mergers
cargo install weavr-cli --no-default-features --features ast-rust,ast-typescript

# Add optional stdio MCP server (`weavr mcp`, zero extra dependencies)
cargo install weavr-cli --features mcp

# Add optional legacy direct AI providers (standalone mode without an external coding agent)
cargo install weavr-cli --features ai-claude

# Everything (jj, all AST languages, optional MCP, all optional legacy direct AI providers)
cargo install weavr-cli --features mcp,ai-all
```

See the [feature flags table](../README.md#feature-flags) for all available flags.

## Install the AI coding agent skill

weavr ships a portable [Agent Skill](../skills/weavr/SKILL.md) (`skills/weavr/SKILL.md`) for Claude Code, Codex, Antigravity, Gemini CLI, Cursor, OpenCode, and other harnesses supporting the open `SKILL.md` standard:

```bash
npx skills add jcucci/weavr
```

See [AI integration](ai.md#portable-agent-skill) for manual copy/symlink paths and optional `weavr mcp` host setup.

## Quick start

### 1. Register the merge driver

```bash
weavr init
```

This creates a `.weavr.toml` config file and registers weavr as a Git merge driver (and optionally as a jj merge tool). See [VCS integration](vcs.md) for details.

### 2. Trigger a merge conflict

```bash
git merge feature-branch
# or
jj new main feature-branch
```

### 3. Resolve conflicts

```bash
# Clear unambiguous structural conflicts deterministically (imports, disjoint declarations)
weavr --headless --strategy ast --partial

# Open the interactive TUI (or review agent-generated proposals)
weavr
weavr --proposals .weavr-proposals.json

# Or resolve headlessly in scripts / CI
weavr --headless --strategy left
```

In the TUI, navigate hunks with `j`/`k`, resolve with `o` (ours), `t` (theirs), `b` (both), or `Enter` (accept proposal), inspect proposal rationale with `?`, then save and quit with `:wq`. See [TUI usage](tui.md) for the full keybinding reference.

### 4. Done

weavr writes the resolved content back to the conflicted files. If `auto_stage` is enabled (or you confirm at the prompt), resolved files are staged automatically.

## Exit codes

| Code | Meaning |
|------|---------|
| `0` | All conflicts resolved successfully |
| `1` | Unresolved conflicts remain |
| `2` | Error (parse failure, IO error, etc.) |

## Platform notes

weavr builds on Linux, macOS, and Windows. The jj feature (enabled by default) requires the `jj` CLI to be installed separately for jj-specific workflows.
