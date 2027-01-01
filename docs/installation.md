# Installation & Quick Start

> **Note:** On `crates.io`, the package name is **`weavr-cli`** (unprefixed `weavr` is an unrelated crate). Both `cargo binstall weavr-cli` and `cargo install --locked weavr-cli` install the **`weavr`** binary with identical default features (`jj`, `ast-all`, `mcp`) and zero HTTP/LLM dependencies.

## Quick binary install via `cargo-binstall` (Recommended)

If you have [`cargo-binstall`](https://github.com/cargo-bins/cargo-binstall) installed, pull the pre-built release binary for your platform with no compilation:

```bash
cargo binstall weavr-cli
```

## Pre-built binaries (GitHub Releases)

Download a pre-built archive for your platform from [GitHub Releases](https://github.com/jcucci/weavr/releases):

| Platform | Target archive |
|----------|----------------|
| Linux (`x86_64`, glibc) | `weavr-vX.Y.Z-x86_64-unknown-linux-gnu.tar.gz` |
| Linux (`x86_64`, static musl) | `weavr-vX.Y.Z-x86_64-unknown-linux-musl.tar.gz` |
| Linux (`aarch64`, glibc) | `weavr-vX.Y.Z-aarch64-unknown-linux-gnu.tar.gz` |
| Linux (`aarch64`, static musl) | `weavr-vX.Y.Z-aarch64-unknown-linux-musl.tar.gz` |
| macOS (Apple Silicon) | `weavr-vX.Y.Z-aarch64-apple-darwin.tar.gz` |
| macOS (Intel) | `weavr-vX.Y.Z-x86_64-apple-darwin.tar.gz` |
| Windows (`x86_64`) | `weavr-vX.Y.Z-x86_64-pc-windows-msvc.zip` |
| Windows (`aarch64`) | `weavr-vX.Y.Z-aarch64-pc-windows-msvc.zip` |

Pre-built release binaries include Jujutsu (`jj`) support, all AST & manifest mergers (`ast-all`: Rust, C#, TypeScript, Go, TOML, JSON), the full agent-first workflow (`inspect`, `resolve`, `--proposals`), and the built-in stdio MCP server (`weavr mcp`) — with zero HTTP or LLM API dependencies.

```bash
# Example (Linux x86_64 — replace VERSION with the desired release tag)
VERSION=v1.0.0
curl -LO "https://github.com/jcucci/weavr/releases/download/${VERSION}/weavr-${VERSION}-x86_64-unknown-linux-gnu.tar.gz"
curl -LO "https://github.com/jcucci/weavr/releases/download/${VERSION}/SHA256SUMS"
sha256sum -c SHA256SUMS --ignore-missing
tar -xzf "weavr-${VERSION}-x86_64-unknown-linux-gnu.tar.gz"
mkdir -p ~/.local/bin
install -m 755 "weavr-${VERSION}-x86_64-unknown-linux-gnu/weavr" ~/.local/bin/weavr
```

## Install from `crates.io` (`cargo install`)

### Prerequisites

- Rust 1.99 or later (install via [rustup](https://rustup.rs/))
- A C compiler (`cc`/`gcc`/`clang`, or MSVC Build Tools on Windows) for the default `tree-sitter` AST grammars (`ast-csharp`, `ast-typescript`, `ast-go`). For a pure-Rust build with no C compiler required, use `--no-default-features --features jj,mcp,ast-rust,ast-toml,ast-json`.

Default installation includes `jj`, `ast-all`, and `mcp` with zero HTTP or LLM API dependencies:

```bash
cargo install --locked weavr-cli
```

### Custom feature flags

```bash
# Minimal build (no jj, no AST mergers, no MCP)
cargo install --locked weavr-cli --no-default-features

# Pure-Rust build with no C compiler (jj, MCP, Rust/TOML/JSON mergers)
cargo install --locked weavr-cli --no-default-features --features jj,mcp,ast-rust,ast-toml,ast-json

# Only Rust and TypeScript AST mergers
cargo install --locked weavr-cli --no-default-features --features ast-rust,ast-typescript

# Add optional legacy direct AI providers (standalone mode without an external coding agent)
cargo install --locked weavr-cli --features ai-claude

# Everything (default features + all optional legacy direct AI providers)
cargo install --locked weavr-cli --features ai-all
```

See the [feature flags table](../README.md#feature-flags) for all available flags.

## Build from source

```bash
git clone https://github.com/jcucci/weavr.git
cd weavr
cargo install --locked --path crates/weavr-cli
```

## Install the AI coding agent skill

weavr ships a portable [Agent Skill](../skills/weavr/SKILL.md) (`skills/weavr/SKILL.md`) for Claude Code, Codex, Antigravity, Gemini CLI, Cursor, OpenCode, and other harnesses supporting the open `SKILL.md` standard:

```bash
npx skills add jcucci/weavr
```

See [AI integration](ai.md#portable-agent-skill) for manual copy/symlink paths and built-in `weavr mcp` host setup.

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
# Clear unambiguous structural conflicts deterministically and inspect what remains
weavr --headless --strategy ast --partial --inspect-remaining --context-lines 8 --include-scope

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

weavr builds on Linux, macOS, and Windows. The `jj` feature (enabled by default) requires the `jj` CLI to be installed separately for jj-specific workflows.
