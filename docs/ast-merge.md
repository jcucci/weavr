# AST Merge

AST merge performs language-aware structural merging, resolving conflicts at the syntax tree level rather than line-by-line. When AST merge can't handle a conflict (unsupported syntax, ambiguous structure), it falls back to text-based resolution automatically.

## Feature flags

All AST language mergers (`ast-all`) are enabled by default in `weavr-cli`. You can select a subset for smaller builds with `--no-default-features`:

| Flag | Language / Format | Parser |
|------|-------------------|--------|
| `ast-rust` | Rust (`.rs`) | `syn` |
| `ast-csharp` | C# (`.cs`) | `tree-sitter` |
| `ast-typescript` | TypeScript / TSX (`.ts`, `.tsx`) | `tree-sitter` |
| `ast-go` | Go (`.go`) | `tree-sitter` |
| `ast-toml` | TOML manifests & config (`.toml`) | `toml` (pure Rust) |
| `ast-json` | JSON manifests & config (`.json`, excluding lockfiles) | `serde_json` (pure Rust) |
| `ast-all` | All of the above *(default)* | — |

```bash
# Install with only Rust and TypeScript AST support
cargo install weavr-cli --no-default-features --features ast-rust,ast-typescript
```

The base `ast` flag is automatically enabled by any language flag.

## How it works

1. Both sides of a conflict are parsed into syntax trees
2. Structural diffing identifies changes at the declaration level (imports, functions, types)
3. Non-overlapping changes are merged automatically with a confidence score
4. Overlapping or ambiguous changes fall back to text-based merging

### When fallback occurs

- Unsupported file type (no matching language feature compiled)
- Parse errors in either side of the conflict
- Overlapping structural changes (e.g., both sides modify the same function body)
- Confidence score below threshold

## TUI workflow

| Key | Action |
|-----|--------|
| `a` | AST merge current hunk |
| `A` | AST merge all unresolved hunks |
| `Enter` | Accept AST suggestion |
| `Esc` | Dismiss suggestion |

AST suggestions appear in the result pane. Review the merged result before accepting.

## Headless workflow

```bash
# Resolve structural conflicts; fall back to left for ambiguous hunks (default)
weavr --headless --strategy ast

# Fall back to a specific text strategy for ambiguous hunks or unsupported languages
weavr --headless --strategy ast --fallback-strategy right

# Abort without writing (exit 1) if any hunk cannot be resolved structurally
weavr --headless --strategy ast --fail-on-ambiguous

# Pre-pass: apply deterministic AST merges and preserve conflict markers for ambiguous hunks
# Exits 0 if all hunks resolved, or 1 if unresolved hunks remain
weavr --headless --strategy ast --partial
```

`--headless --strategy ast --partial` is ideal as a zero-token pre-pass for human or AI-agent workflows: trivial import and disjoint declaration conflicts are resolved deterministically while genuinely ambiguous hunks remain marked for review. With `--format=json`, each file entry reports `hunks_resolved`, `unresolved_hunks`, and per-hunk `strategy` (`"ast_merged"` or `"unresolved"`).

## Merge driver workflow

```bash
weavr merge-driver --strategy ast %O %A %B %L %P
```

`weavr merge-driver --strategy ast` uses `%P` to detect the file's language:
- When every conflict hunk resolves structurally, it writes the merged file and exits `0`.
- When some hunks cannot be merged structurally and `--fallback-strategy` is omitted, it writes the partially merged file with conflict markers preserved for the ambiguous hunks and exits `1`, so Git/jj marks the file conflicted with only the remaining conflicts.
- When `--fallback-strategy` (`left`, `right`, or `both`) is provided, ambiguous hunks use that fallback and the driver exits `0`.

## Scripted `resolve` workflow

`weavr resolve` accepts `"strategy": "ast"` in `version: 1` multi-file manifests (as well as legacy single-file `{ "resolutions": [...] }` maps):

```json
{
  "version": 1,
  "files": [
    {
      "path": "src/lib.rs",
      "resolutions": [
        { "hunk_id": 0, "expected_hash": "a1b2c3d4e5f60708", "strategy": "ast" },
        { "hunk_id": 1, "expected_hash": "9f8e7d6c5b4a3210", "strategy": "manual", "content": "fn greet() { ... }" }
      ]
    }
  ]
}
```

## Supported merge operations

- **Import / `use` deduplication**: Merges import/use statements without duplicates (including 3-way deletion tracking)
- **Disjoint top-level declarations (verbatim formatting)**: Combines disjoint functions, types, and constants while preserving original multi-line formatting and comments
- **Intra-declaration structural merges**:
  - Rust: `impl` block methods/consts/types, named `struct` fields (full items and intra-block fragments), `enum` variants (excluding `#[repr(...)]` and explicit discriminants), disjoint `match` arms (excluding wildcards, bindings, guards, and overlapping patterns), and struct literal initializers
  - C# / Go: class, interface, and struct member additions
- **Manifest & config key-level merging**:
  - TOML (`Cargo.toml`, `.weavr.toml`, etc.): 2-way and 3-way recursive table and bare key-value merges (keeping inline table syntax inside existing sections and preserving verbatim formatting on disjoint additions)
  - JSON (`package.json`, `tsconfig.json`, etc.): 2-way and 3-way recursive object merges and intra-object property fragments (including trailing-comma handling, duplicate-key rejection, and automatic exclusion of lockfiles such as `package-lock.json` and `npm-shrinkwrap.json`)
- **Strict graceful fallback**: Any conflicting body, scalar/array mismatch, order-sensitive construct, or multi-sided conflict bails out cleanly to text or agent resolution
