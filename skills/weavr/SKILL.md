---
name: weavr
description: Resolve Git and Jujutsu (jj) merge, rebase, or cherry-pick conflicts deterministically using the `weavr` CLI. Use whenever a repository has merge conflicts, conflict markers (`<<<<<<<`, `=======`, `>>>>>>>`, or `jj` `+++++++`/`%%%%%%%` markers), or the user asks to inspect, resolve, or propose merge conflict resolutions with weavr.
---

# weavr — Structured Merge Conflict Resolution

Run all commands from the repository root (`command -v weavr` first; if missing, stop and tell the user to run `cargo install weavr-cli`). `--vcs auto` detects `jj` first, then Git (pass `--vcs git` or `--vcs jj` in colocated repos).

## Mode A — Direct Resolution (when user asked to resolve conflicts)

### 1. Discover, AST pre-merge, and inspect remaining hunks (single call)

```bash
weavr inspect --apply-ast --no-stage --context-lines 8 --include-scope
```

This single JSON command auto-discovers conflicted files across Git/`jj`, deterministically merges unambiguous structural hunks (imports, disjoint declarations) while preserving markers for semantic hunks, and returns freshly re-indexed remaining hunks with enclosing symbol/signature `scope`:

```json
{
  "ast_merge": { "results": [{ "path": "src/lib.rs", "hunks_resolved": 1, "unresolved_hunks": [1], "written": true, "hunks": [...] }] },
  "files": [{
    "file": "src/lib.rs", "language": "rust", "format": "git",
    "hunks": [{ "id": 0, "content_hash": "a1b2c3d4e5f60708", "left": "...", "right": "...", "base": "...", "context": { "before": [], "after": [], "start_line_left": 10, "start_line_right": 10 }, "scope": { "symbol": "foo", "signature": "pub fn foo() -> i32", "start_line": 8, "end_line": 16 } }]
  }]
}
```

- Works equally well for tiny 1-hunk conflicts and large repos (no prior `weavr --check` needed). Add `--dry-run` to preview without writing.
- If `"files": []`, zero conflicts remain — skip straight to running the project's test suite.

### 2. Reason and apply a hash-guarded manifest (single call)

Read surrounding code/types/tests and `git log --merge` / `jj log` as needed, then pipe a `version: 1` manifest to `weavr resolve` mapping `files[].file` -> `path`, `hunks[].id` -> `hunk_id`, and `hunks[].content_hash` -> `expected_hash`:

```bash
weavr resolve --resolutions - --fail-on-ambiguous --format=json <<'EOF'
{
  "version": 1,
  "files": [{
    "path": "src/lib.rs",
    "resolutions": [{
      "hunk_id": 0,
      "expected_hash": "a1b2c3d4e5f60708",
      "strategy": "manual",
      "content": "fn timeout() -> u64 { 60 }",
      "confidence": 92,
      "rationale": "Adopted right branch timeout increase required by retry tests"
    }]
  }]
}
EOF
```

- `strategy`: `"left"` (ours/side 1), `"right"` (theirs/side 2), `"both"` (add `--dedupe` to deduplicate), `"manual"` (requires `"content"` with zero conflict markers), or `"ast"`.
- Validates all files, `hunk_id`s, and `expected_hash` values in memory before atomic writes.
- Response includes `"remaining_repo_conflicts": { "files": [], "total_conflicts": 0 }` — no trailing `weavr --check --quiet` needed. Confirm `total_conflicts == 0`, then run the repository's build/test suite (e.g., `cargo test`, `npm test`, `go test ./...`, `dotnet test`).

## Mode B — Proposal-Only TUI Review (default when edits aren't authorized or conflicts are ambiguous)

### 1. Read-only inspect (no files modified)

```bash
weavr inspect --context-lines 8 --include-ast-preview --include-scope
```

Use `"strategy": "ast"` in the manifest for hunks where `ast_preview.available` is `true`, and `"left"`/`"right"`/`"both"`/`"manual"` for the rest.

### 2. Write, dry-run validate, and hand off for TUI review

Write the `version: 1` manifest to `.weavr-proposals.json` in Git repos — or `/tmp/weavr-proposals.json` in `jj` repos (unless `.weavr-proposals.json` is gitignored, so `jj` does not auto-snapshot it into `@`). Validate without touching conflicted files:

```bash
weavr resolve --resolutions .weavr-proposals.json --dry-run --format=json
```

Instruct the user to review and apply hunk-by-hunk in the TUI (use `/tmp/weavr-proposals.json` in `jj`):

```bash
weavr --proposals .weavr-proposals.json
```

Note for the user: ghost-text previews show strategy + confidence (`?` rationale, `Enter` accept, `Esc` dismiss, `o`/`t`/`b`/`i`/`e` override, `:accept-all`, `:wq` save & quit; stale hashes are flagged `STALE`); delete the proposals file after review.

## Git / Jujutsu (`jj`) & Exit Codes

- Supports Git (`2-way`, `diff3`) and `jj` (`jj_snapshot`, `jj_diff`) natively (`base` is `null` for Git 2-way).
- In `jj`, clearing conflict markers resolves conflicts automatically on the next `jj` command (e.g., `jj status`); never run `jj squash` unless asked.
- Exit codes: `0` success / clean, `1` unresolved conflicts remain (e.g., `--check`, `--fail-on-ambiguous`, `--headless --partial`), `2` error (stderr JSON `{"error": "..."}`).

## Guardrails

- **Never edit conflict markers with raw text tools** (`sed`, direct file edits) when `weavr` is available — always use `weavr inspect --apply-ast`, `weavr resolve`, or a proposals manifest.
- **Never drop non-conflicting code** or embed conflict markers (`<<<<<<<`, `=======`, `>>>>>>>`, or 7+ `+`/`-`/`%`) inside `"manual"` `content`.
- **Always include fresh `expected_hash`** from the latest `weavr inspect` output; never reuse pre-AST hunk IDs or hashes.
- **Never apply changes silently** — only run `--apply-ast` or `weavr resolve` (without `--dry-run`) when the user asked to resolve conflicts directly; otherwise write proposals for `weavr --proposals`.
- **Never launch interactive TUI mode** (`weavr` / `weavr --proposals`) from a non-interactive shell — hand the command to the user.
- **Never auto-stage, squash, or commit** (`--auto-stage`, `git add`, `git commit`, `git rebase --continue`, `jj squash`) unless explicitly requested.
